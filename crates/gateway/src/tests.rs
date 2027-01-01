//! Gateway tests that do not need a database: the router is built on an
//! in-memory [`Backend`] so the auth, authz, quota, SSE and M1 CRUD paths can
//! be exercised end to end.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Duration as ChronoDuration, NaiveDate, Utc};
use hmac::{Hmac, Mac};
use lanting_agent::{CancelRegistry, Quota};
use lanting_auth::{
    AccessTokenResolver, AuthConfig, AuthState, GeneratedIds, Principal, PrincipalResolver,
    SamlConfig,
};
use lanting_authz::Role;
use lanting_computer::{ComputerError, ComputerState, CreateComputer};
use lanting_knowledge::S3Store;
use lanting_store::{
    AgentId, AgentListingId, ApprovalId, ApprovalStatus, ChunkId, CollectionId, ComputerId,
    DocumentId, DocumentStatus, EventRow, McpServerId, SkillId, StoreError, UserFileId,
    media::GeneratedMediaContent,
};
use lanting_types::{
    EventSeq, Message, MessageId, Part, ProjectId, RunEventKind, RunId, RunStatus, SessionId,
    SpaceId, TenantId, UserId,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tower::ServiceExt;
use uuid::Uuid;

use super::*;
use crate::predictions::{mock_prediction, prediction_transcript};
use crate::routes::{MAX_CONTENT_BYTES, MAX_QUERY_CHARS, MAX_SESSION_DRAFT_CHARS};
use crate::state::{
    CreateSpaceInput, SessionTurnPageView, SessionTurnView, UpdateSpaceInput,
    current_locked_chat_unlock_hash,
};

const TOKEN: &str = "dev-token";

fn timestamp() -> DateTime<Utc> {
    DateTime::from_timestamp(1_700_000_000, 0).unwrap()
}

fn mock_agent_actions(
    inputs: Vec<AgentActionInput>,
    existing: &[AgentActionView],
) -> Vec<AgentActionView> {
    inputs
        .into_iter()
        .map(|input| {
            let previous = existing.iter().find(|action| action.name == input.name);
            let has_existing_secret = previous.is_some_and(|action| action.has_auth_secret);
            let has_auth_secret = matches!(
                input.auth_type,
                lanting_store::agent_actions::AgentActionAuthType::Bearer
                    | lanting_store::agent_actions::AgentActionAuthType::ApiKey
            ) && !input.clear_auth_secret
                && (input.auth_secret.is_some() || has_existing_secret);
            let has_existing_oauth_secret =
                previous.is_some_and(|action| action.has_oauth_client_secret);
            let has_oauth_client_secret = input.auth_type
                == lanting_store::agent_actions::AgentActionAuthType::OAuth
                && !input.clear_oauth_client_secret
                && (input.oauth_client_secret.is_some() || has_existing_oauth_secret);
            let oauth_config_changed = previous.is_none_or(|action| {
                action.oauth_authorization_url != input.oauth_authorization_url
                    || action.oauth_token_url != input.oauth_token_url
                    || action.oauth_client_id != input.oauth_client_id
                    || action.oauth_scopes != input.oauth_scopes
                    || action.oauth_token_exchange_method != input.oauth_token_exchange_method
                    || input.oauth_client_secret.is_some()
                    || input.clear_oauth_client_secret
            });
            AgentActionView {
                name: input.name,
                description: input.description,
                method: input.method.to_ascii_uppercase(),
                url: input.url,
                parameters: input.parameters,
                request_body: input.request_body,
                request_body_required: input.request_body_required,
                auth_type: input.auth_type,
                auth_name: input.auth_name,
                auth_location: input.auth_location,
                has_auth_secret,
                oauth_authorization_url: input.oauth_authorization_url,
                oauth_token_url: input.oauth_token_url,
                oauth_client_id: input.oauth_client_id,
                has_oauth_client_secret,
                oauth_scopes: input.oauth_scopes,
                oauth_token_exchange_method: input.oauth_token_exchange_method,
                oauth_connected: input.auth_type
                    == lanting_store::agent_actions::AgentActionAuthType::OAuth
                    && previous.is_some_and(|action| action.oauth_connected)
                    && !oauth_config_changed,
            }
        })
        .collect()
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

fn project_id() -> ProjectId {
    ProjectId::new(Uuid::from_u128(0x0f))
}

fn credential_id() -> Uuid {
    Uuid::from_u128(0xc0de)
}

fn collection_id() -> CollectionId {
    CollectionId::new(Uuid::from_u128(0xc011))
}

fn document_id() -> DocumentId {
    DocumentId::new(Uuid::from_u128(0xd0c))
}

fn computer_id() -> ComputerId {
    ComputerId::new(Uuid::from_u128(0xc0_0001))
}

fn approval_id() -> ApprovalId {
    ApprovalId::new(Uuid::from_u128(0xa991))
}

fn chunk_id() -> ChunkId {
    ChunkId::new(Uuid::from_u128(0xc4))
}

pub(crate) fn auth_state(role: Role) -> AuthState {
    AuthState::new(AuthConfig {
        token: TOKEN.to_owned(),
        tenant_id: tenant_id(),
        space_id: space_id(),
        user_id: UserId::new(Uuid::from_u128(0x0e)),
        role,
        generated: GeneratedIds::default(),
        oidc: None,
        saml: None,
    })
}

fn principal_for(user_id: UserId, role: Role) -> Principal {
    Principal {
        tenant_id: tenant_id(),
        space_id: space_id(),
        user_id,
        role,
    }
}

/// A credential as the mock stores it: the redacted view plus its revocation
/// stamp, mirroring the `revoked_at` column of `provider_credentials`.
#[derive(Clone, Debug)]
struct StoredCredential {
    view: CredentialView,
    /// `Some` once the credential was revoked; the row is kept, like the real
    /// `credentials::revoke` does.
    revoked_at: Option<DateTime<Utc>>,
}

/// A private draft as the mock stores it: text plus its last-save timestamp.
type StoredSessionDraft = (String, DateTime<Utc>);

/// A Canvas download ticket as the mock stores it.
type StoredArtifactExport = (ArtifactView, String, DateTime<Utc>);
/// A personal file download ticket as the mock stores it.
type StoredFileExport = (UserFileView, DateTime<Utc>);

/// In-memory [`Backend`] recording what the handlers asked for.
pub(crate) struct MockBackend {
    sessions: Mutex<Vec<SessionView>>,
    drafts: Mutex<HashMap<(SessionId, UserId), StoredSessionDraft>>,
    messages: Mutex<Vec<Message>>,
    participants: Mutex<Vec<(SessionId, SessionParticipantView)>>,
    message_authors: Mutex<Vec<(SessionId, MessageAuthorView)>>,
    read_cursors: Mutex<Vec<(SessionId, SessionReadCursorView)>>,
    display_name: Mutex<Option<String>>,
    preferences: Mutex<Value>,
    builder_profile: Mutex<BuilderProfileView>,
    public_profile: Mutex<MockPublicProfile>,
    locked_sessions: Mutex<HashSet<SessionId>>,
    locked_pin: Mutex<Option<MockLockedChatPin>>,
    locked_unlock: Mutex<Option<MockLockedChatUnlock>>,
    runs: Mutex<Vec<RunView>>,
    last_run_options: Mutex<Option<RunOptions>>,
    events: Mutex<Vec<EventRow>>,
    projects: Mutex<Vec<ProjectView>>,
    project_members: Mutex<Vec<(ProjectId, ProjectMemberView)>>,
    project_shares: Mutex<Vec<(ProjectShareView, String)>>,
    credentials: Mutex<Vec<StoredCredential>>,
    collections: Mutex<Vec<CollectionView>>,
    documents: Mutex<Vec<DocumentView>>,
    computers: Mutex<Vec<ComputerView>>,
    environment_profiles: Mutex<Vec<EnvironmentProfileView>>,
    environment_secrets: Mutex<HashMap<String, (EnvironmentSecretView, String)>>,
    approvals: Mutex<Vec<ApprovalView>>,
    feedback: Mutex<Vec<MessageFeedbackView>>,
    shares: Mutex<Vec<(SessionShareView, String)>>,
    media: Mutex<Vec<(String, GeneratedMediaContent)>>,
    media_items: Mutex<Vec<MediaItemView>>,
    prompts: Mutex<Vec<PromptView>>,
    tasks: Mutex<Vec<ScheduledTaskView>>,
    task_webhooks: Mutex<HashMap<Uuid, MockTaskWebhook>>,
    task_shares: Mutex<Vec<MockTaskShare>>,
    sites: Mutex<Vec<MockSite>>,
    pulses: Mutex<Vec<PulseDigestView>>,
    notifications: Mutex<Vec<NotificationView>>,
    artifacts: Mutex<Vec<ArtifactView>>,
    artifact_comments: Mutex<Vec<ArtifactCommentView>>,
    artifact_versions: Mutex<Vec<(Uuid, ArtifactVersionView)>>,
    artifact_shares: Mutex<Vec<(ArtifactShareView, String)>>,
    artifact_exports: Mutex<HashMap<String, StoredArtifactExport>>,
    file_exports: Mutex<HashMap<String, StoredFileExport>>,
    saml_identities: Mutex<HashMap<(String, String), UserId>>,
    saml_assertions: Mutex<HashSet<String>>,
    saml_requests: Mutex<HashMap<String, SamlAuthRequestRow>>,
    saml_codes: Mutex<HashMap<String, SamlAuthCodeRow>>,
    memories: Mutex<Vec<MemoryView>>,
    user_files: Mutex<Vec<UserFileView>>,
    agents: Mutex<Vec<AgentView>>,
    agent_versions: Mutex<Vec<AgentVersionView>>,
    agent_shares: Mutex<Vec<(AgentShareView, String)>>,
    agent_store_listings: Mutex<Vec<(AgentStoreListingView, AgentView)>>,
    agent_store_installations: Mutex<HashMap<AgentListingId, AgentId>>,
    agent_store_favorites: Mutex<HashSet<(UserId, AgentListingId)>>,
    agent_store_metrics: Mutex<Vec<(AgentListingId, NaiveDate, i64, i64)>>,
    agent_action_oauth_connections: Mutex<HashMap<(AgentId, String, UserId), bool>>,
    agent_action_oauth_pending: Mutex<HashMap<String, (AgentId, String, UserId)>>,
    mcp_servers: Mutex<Vec<McpServerView>>,
    mcp_oauth_connections: Mutex<HashMap<(McpServerId, UserId), Vec<MockMcpOAuthAccount>>>,
    mcp_oauth_pending: Mutex<HashMap<String, MockMcpOAuthPending>>,
    github_connection: Mutex<GitHubConnectionView>,
    gitlab_connection: Mutex<GitLabConnectionView>,
    agent_hooks: Mutex<Vec<AgentHookView>>,
    skills: Mutex<Vec<SkillView>>,
    space_settings: Mutex<SpaceSettingsView>,
    workspace_domains: Mutex<Vec<WorkspaceDomainView>>,
    audit_webhook: Mutex<AuditWebhookView>,
    audit_webhook_secret: Mutex<String>,
    pats: Mutex<Vec<(PatView, String)>>,
    service_accounts: Mutex<Vec<ServiceAccountView>>,
    service_account_tokens: Mutex<HashMap<Uuid, Vec<(ServiceAccountTokenView, String)>>>,
    scim_users: Mutex<Vec<ScimUserView>>,
    spaces: Mutex<Vec<MembershipView>>,
    members: Mutex<Vec<MemberView>>,
    invitations: Mutex<Vec<(InvitationView, String)>>,
    audit_events: Mutex<Vec<AuditEventView>>,
    /// When set, `create_computer` reports the space quota as exhausted.
    computer_quota_reached: bool,
    hits: Mutex<Vec<SearchHitView>>,
    usage: Mutex<UsageView>,
    /// What `count_runs_between` reports, i.e. the runs already used today.
    runs_today: Mutex<i64>,
    user_runs_today: Mutex<HashMap<UserId, i64>>,
    /// Whether `POST /credentials` is allowed to seal a key.
    byok: bool,
    /// When set, `get_run` reports a run as cancelled once its marker is
    /// present — the stand-in for a worker that has observed the marker.
    observer: Option<Arc<CancelRegistry>>,
    /// When set, only this many `get_run` calls succeed before the run
    /// disappears, so the cancel handler's re-read can be made to fail.
    reads_left: Mutex<Option<usize>>,
}

#[derive(Clone, Debug)]
struct MockTaskWebhook {
    token_hash: String,
    created_at: DateTime<Utc>,
    last_triggered_at: Option<DateTime<Utc>>,
}

#[derive(Clone, Debug)]
struct MockTaskShare {
    view: TaskShareView,
    token_hash: String,
    task_id: Uuid,
}

#[derive(Clone, Debug)]
struct MockSite {
    view: SiteView,
    content: String,
    owner_id: Option<UserId>,
}

#[derive(Clone, Debug, Default)]
struct MockPublicProfile {
    slug: Option<String>,
    bio: String,
    is_public: bool,
    site_ids: Vec<Uuid>,
    updated_at: Option<DateTime<Utc>>,
}

#[derive(Clone, Debug)]
struct MockLockedChatPin {
    hash: String,
    failed_attempts: i32,
    locked_until: Option<DateTime<Utc>>,
}

#[derive(Clone, Debug)]
struct MockLockedChatUnlock {
    hash: String,
    expires_at: DateTime<Utc>,
}

#[derive(Clone, Debug)]
struct MockMcpOAuthAccount {
    id: Uuid,
    label: String,
    account_hint: String,
    is_default: bool,
    connected_at: DateTime<Utc>,
}

#[derive(Clone, Debug)]
struct MockMcpOAuthPending {
    user_id: UserId,
    server_id: McpServerId,
    connection_id: Uuid,
    label: String,
    account_hint: String,
}

impl Default for MockBackend {
    fn default() -> Self {
        Self {
            sessions: Mutex::new(Vec::new()),
            drafts: Mutex::new(HashMap::new()),
            messages: Mutex::new(Vec::new()),
            participants: Mutex::new(Vec::new()),
            message_authors: Mutex::new(Vec::new()),
            read_cursors: Mutex::new(Vec::new()),
            display_name: Mutex::new(None),
            preferences: Mutex::new(json!({})),
            builder_profile: Mutex::new(BuilderProfileView {
                display_name: "Member".to_owned(),
                website_url: None,
                domain: None,
                domain_verified: false,
                verification_token: None,
                verification_record: None,
                verification_value: None,
                verified_at: None,
                updated_at: None,
            }),
            public_profile: Mutex::new(MockPublicProfile::default()),
            locked_sessions: Mutex::new(HashSet::new()),
            locked_pin: Mutex::new(None),
            locked_unlock: Mutex::new(None),
            runs: Mutex::new(Vec::new()),
            last_run_options: Mutex::new(None),
            events: Mutex::new(Vec::new()),
            projects: Mutex::new(Vec::new()),
            project_members: Mutex::new(Vec::new()),
            project_shares: Mutex::new(Vec::new()),
            credentials: Mutex::new(Vec::new()),
            collections: Mutex::new(Vec::new()),
            documents: Mutex::new(Vec::new()),
            computers: Mutex::new(Vec::new()),
            environment_profiles: Mutex::new(Vec::new()),
            environment_secrets: Mutex::new(HashMap::new()),
            approvals: Mutex::new(Vec::new()),
            feedback: Mutex::new(Vec::new()),
            shares: Mutex::new(Vec::new()),
            media: Mutex::new(Vec::new()),
            media_items: Mutex::new(Vec::new()),
            prompts: Mutex::new(Vec::new()),
            tasks: Mutex::new(Vec::new()),
            task_webhooks: Mutex::new(HashMap::new()),
            task_shares: Mutex::new(Vec::new()),
            sites: Mutex::new(Vec::new()),
            pulses: Mutex::new(Vec::new()),
            notifications: Mutex::new(Vec::new()),
            artifacts: Mutex::new(Vec::new()),
            artifact_comments: Mutex::new(Vec::new()),
            artifact_versions: Mutex::new(Vec::new()),
            artifact_shares: Mutex::new(Vec::new()),
            artifact_exports: Mutex::new(HashMap::new()),
            file_exports: Mutex::new(HashMap::new()),
            saml_identities: Mutex::new(HashMap::new()),
            saml_assertions: Mutex::new(HashSet::new()),
            saml_requests: Mutex::new(HashMap::new()),
            saml_codes: Mutex::new(HashMap::new()),
            memories: Mutex::new(Vec::new()),
            user_files: Mutex::new(Vec::new()),
            agents: Mutex::new(Vec::new()),
            agent_versions: Mutex::new(Vec::new()),
            agent_shares: Mutex::new(Vec::new()),
            agent_store_listings: Mutex::new(Vec::new()),
            agent_store_installations: Mutex::new(HashMap::new()),
            agent_store_favorites: Mutex::new(HashSet::new()),
            agent_store_metrics: Mutex::new(Vec::new()),
            agent_action_oauth_connections: Mutex::new(HashMap::new()),
            agent_action_oauth_pending: Mutex::new(HashMap::new()),
            mcp_servers: Mutex::new(Vec::new()),
            mcp_oauth_connections: Mutex::new(HashMap::new()),
            mcp_oauth_pending: Mutex::new(HashMap::new()),
            github_connection: Mutex::new(GitHubConnectionView::disconnected()),
            gitlab_connection: Mutex::new(GitLabConnectionView::disconnected()),
            agent_hooks: Mutex::new(Vec::new()),
            skills: Mutex::new(Vec::new()),
            space_settings: Mutex::new(SpaceSettingsView {
                allowed_models: Vec::new(),
                allowed_ip_cidrs: Vec::new(),
                agent_store_browsing_enabled: true,
                agent_store_publishing_enabled: true,
                default_model: None,
                embedding_model: None,
                speech_model: None,
                transcription_model: None,
                workspace_instructions: String::new(),
                retention_days: None,
                run_quota_per_day: None,
                member_run_quota_per_day: None,
                legal_hold: false,
                legal_hold_reason: String::new(),
                legal_hold_updated_at: None,
                updated_at: timestamp(),
            }),
            workspace_domains: Mutex::new(Vec::new()),
            audit_webhook: Mutex::new(AuditWebhookView {
                configured: false,
                enabled: false,
                endpoint: None,
                secret_configured: false,
                secret: None,
                updated_at: None,
                last_delivery_at: None,
                last_error: None,
                consecutive_failures: 0,
            }),
            audit_webhook_secret: Mutex::new(String::new()),
            pats: Mutex::new(Vec::new()),
            service_accounts: Mutex::new(Vec::new()),
            service_account_tokens: Mutex::new(HashMap::new()),
            scim_users: Mutex::new(Vec::new()),
            spaces: Mutex::new(vec![MembershipView {
                space_id: space_id(),
                space_name: "Test Space".to_owned(),
                space_description: String::new(),
                parent_space_id: None,
                inherit_from_parent: true,
                role: Role::Owner,
                created_at: timestamp(),
            }]),
            members: Mutex::new(vec![MemberView {
                user_id: UserId::new(Uuid::from_u128(0x0e)),
                email: "owner@example.invalid".to_owned(),
                display_name: "Owner".to_owned(),
                role: Role::Owner,
                created_at: timestamp(),
            }]),
            invitations: Mutex::new(Vec::new()),
            audit_events: Mutex::new(Vec::new()),
            computer_quota_reached: false,
            hits: Mutex::new(Vec::new()),
            usage: Mutex::new(UsageView::default()),
            runs_today: Mutex::new(0),
            user_runs_today: Mutex::new(HashMap::new()),
            byok: true,
            observer: None,
            reads_left: Mutex::new(None),
        }
    }
}

impl MockBackend {
    fn apply_mcp_accounts(&self, server: &mut McpServerView, user_id: UserId) {
        let accounts = self
            .mcp_oauth_connections
            .lock()
            .unwrap()
            .get(&(server.id, user_id))
            .cloned()
            .unwrap_or_default();
        server.oauth_connections = accounts
            .iter()
            .map(|account| McpOAuthConnectionView {
                id: account.id,
                label: account.label.clone(),
                account_hint: account.account_hint.clone(),
                is_default: account.is_default,
                expires_at: Some(timestamp()),
                scope: Some("read write".to_owned()),
                connected_at: Some(account.connected_at),
            })
            .collect();
        server.oauth_default_connection_id = accounts
            .iter()
            .find(|account| account.is_default)
            .map(|account| account.id);
        server.oauth_connected = !accounts.is_empty();
        server.oauth_expires_at = (!accounts.is_empty()).then_some(timestamp());
        server.oauth_scope = (!accounts.is_empty()).then(|| "read write".to_owned());
    }

    fn locked_chat_unlocked(&self) -> bool {
        let Some(presented) = current_locked_chat_unlock_hash() else {
            return false;
        };
        self.locked_unlock
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|grant| grant.hash == presented && grant.expires_at > Utc::now())
    }

    fn session_accessible(&self, session_id: SessionId) -> bool {
        !self.locked_sessions.lock().unwrap().contains(&session_id) || self.locked_chat_unlocked()
    }

    fn locked_pin_view(&self) -> LockedChatPinView {
        let pin = self.locked_pin.lock().unwrap().clone();
        let now = Utc::now();
        match pin {
            None => LockedChatPinView {
                configured: false,
                locked_until: None,
                attempts_remaining: lanting_store::locked_chat::MAX_FAILED_PIN_ATTEMPTS,
            },
            Some(pin) => {
                let locked_until = pin.locked_until.filter(|until| *until > now);
                LockedChatPinView {
                    configured: true,
                    locked_until,
                    attempts_remaining: if locked_until.is_some() {
                        0
                    } else {
                        (lanting_store::locked_chat::MAX_FAILED_PIN_ATTEMPTS - pin.failed_attempts)
                            .max(0)
                    },
                }
            }
        }
    }

    fn verify_mock_pin(&self, pin: &str) -> Result<(), LockedChatError> {
        let mut stored = self.locked_pin.lock().unwrap();
        let Some(current) = stored.as_mut() else {
            return Err(LockedChatError::PinNotConfigured);
        };
        let now = Utc::now();
        if let Some(until) = current.locked_until.filter(|until| *until > now) {
            return Err(LockedChatError::Throttled(until));
        }
        if lanting_store::locked_chat::verify_pin_hash(pin, &current.hash)? {
            current.failed_attempts = 0;
            current.locked_until = None;
            return Ok(());
        }
        current.failed_attempts = current.failed_attempts.saturating_add(1);
        if current.failed_attempts >= lanting_store::locked_chat::MAX_FAILED_PIN_ATTEMPTS {
            current.failed_attempts = 0;
            let until =
                now + ChronoDuration::minutes(lanting_store::locked_chat::PIN_LOCKOUT_MINUTES);
            current.locked_until = Some(until);
            Err(LockedChatError::Throttled(until))
        } else {
            Err(LockedChatError::InvalidPin)
        }
    }

    fn profile_site(view: &SiteView) -> PublicProfileSiteView {
        PublicProfileSiteView {
            id: view.id,
            slug: view.slug.clone(),
            title: view.title.clone(),
            description: view.description.clone(),
            kind: view.kind.clone(),
            language: view.language.clone(),
            path: view.path.clone(),
            updated_at: view.updated_at,
        }
    }

    fn my_public_profile(&self, user_id: UserId) -> MyPublicProfileView {
        let profile = self.public_profile.lock().unwrap().clone();
        let sites = self.sites.lock().unwrap();
        let selected = profile
            .site_ids
            .iter()
            .filter_map(|site_id| {
                sites
                    .iter()
                    .find(|site| site.view.id == *site_id)
                    .map(|site| Self::profile_site(&site.view))
            })
            .collect::<Vec<_>>();
        let available = sites
            .iter()
            .filter(|site| site.owner_id == Some(user_id))
            .map(|site| Self::profile_site(&site.view))
            .collect::<Vec<_>>();
        MyPublicProfileView {
            display_name: self
                .display_name
                .lock()
                .unwrap()
                .clone()
                .unwrap_or_else(|| "Member".to_owned()),
            path: profile
                .slug
                .as_ref()
                .map(|slug| format!("/profiles/{slug}")),
            slug: profile.slug,
            bio: profile.bio,
            is_public: profile.is_public,
            sites: selected,
            available_sites: available,
            updated_at: profile.updated_at,
        }
    }

    fn project_role_for(&self, project: &ProjectView, actor: Principal) -> Option<String> {
        if matches!(actor.role, Role::Owner | Role::Admin)
            || project.created_by_user_id == Some(actor.user_id)
        {
            return Some("owner".to_owned());
        }
        if actor.role == Role::Viewer {
            return self
                .project_members
                .lock()
                .unwrap()
                .iter()
                .any(|(project_id, member)| {
                    *project_id == project.id && member.user_id == actor.user_id
                })
                .then(|| "viewer".to_owned())
                .or_else(|| (project.visibility == "space").then(|| "viewer".to_owned()));
        }
        if project.visibility == "space" {
            return Some("editor".to_owned());
        }
        self.project_members
            .lock()
            .unwrap()
            .iter()
            .find(|(project_id, member)| {
                *project_id == project.id && member.user_id == actor.user_id
            })
            .map(|(_, member)| member.role.clone())
    }

    fn project_role(&self, project_id: ProjectId) -> Option<(ProjectView, String)> {
        let project = self
            .projects
            .lock()
            .unwrap()
            .iter()
            .find(|project| project.id == project_id)
            .cloned()?;
        let role = match crate::state::current_actor() {
            Some(actor) => self.project_role_for(&project, actor)?,
            None => "owner".to_owned(),
        };
        Some((project, role))
    }

    fn record_artifact_version(&self, artifact: &ArtifactView, user_id: Option<UserId>) {
        self.artifact_versions.lock().unwrap().push((
            artifact.id,
            ArtifactVersionView {
                version: artifact.version,
                title: artifact.title.clone(),
                language: artifact.language.clone(),
                content: artifact.content.clone(),
                created_by_user_id: user_id,
                created_at: artifact.updated_at,
            },
        ));
    }

    fn record_agent_version(&self, agent: &AgentView, user_id: Option<UserId>) {
        self.agent_versions.lock().unwrap().push(AgentVersionView {
            agent_id: agent.id,
            version: agent.version,
            name: agent.name.clone(),
            role: agent.role.clone(),
            description: agent.description.clone(),
            system_prompt: agent.system_prompt.clone(),
            model: agent.model.clone(),
            tools: agent.tools.clone(),
            skills: agent.skills.clone(),
            mcp_server_ids: agent.mcp_server_ids.clone(),
            budget: agent.budget.clone(),
            conversation_starters: agent.conversation_starters.clone(),
            knowledge_collection_ids: agent.knowledge_collection_ids.clone(),
            actions: agent.actions.clone(),
            visibility: agent.visibility.clone(),
            created_by_user_id: user_id,
            created_at: agent.updated_at,
        });
    }

    fn sync_agent_store_snapshot(&self, agent: &AgentView) {
        let mut listings = self.agent_store_listings.lock().unwrap();
        for (listing, snapshot) in listings.iter_mut() {
            if snapshot.id != agent.id {
                continue;
            }
            listing.name.clone_from(&agent.name);
            listing.role.clone_from(&agent.role);
            listing.description.clone_from(&agent.description);
            listing.version = agent.version;
            listing.model.clone_from(&agent.model);
            listing.tools.clone_from(&agent.tools);
            listing.skills.clone_from(&agent.skills);
            listing.mcp_servers = agent
                .mcp_server_ids
                .iter()
                .map(ToString::to_string)
                .collect();
            listing
                .conversation_starters
                .clone_from(&agent.conversation_starters);
            listing.actions = agent
                .actions
                .iter()
                .map(|action| action.name.clone())
                .collect();
            listing.published = listing.published && agent.enabled && agent.visibility == "team";
            listing.updated_at = timestamp();
            *snapshot = agent.clone();
        }
    }

    fn record_agent_store_metric(&self, listing_id: AgentListingId, installs: i64, runs: i64) {
        let day = Utc::now().date_naive();
        let mut metrics = self.agent_store_metrics.lock().unwrap();
        if let Some((_, _, stored_installs, stored_runs)) = metrics
            .iter_mut()
            .find(|(id, stored_day, _, _)| *id == listing_id && *stored_day == day)
        {
            *stored_installs += installs;
            *stored_runs += runs;
        } else {
            metrics.push((listing_id, day, installs, runs));
        }
    }

    fn record_agent_store_run(&self, agent_id: Option<AgentId>) {
        let Some(agent_id) = agent_id else {
            return;
        };
        let installations = self.agent_store_installations.lock().unwrap().clone();
        let mut listings = self.agent_store_listings.lock().unwrap();
        let mut matched = Vec::new();
        for (listing, snapshot) in listings.iter_mut() {
            if snapshot.id == agent_id || installations.get(&listing.id).copied() == Some(agent_id)
            {
                listing.run_count += 1;
                listing.updated_at = timestamp();
                matched.push(listing.id);
            }
        }
        drop(listings);
        for listing_id in matched {
            self.record_agent_store_metric(listing_id, 0, 1);
        }
    }

    fn scim_snapshot(&self) -> Vec<ScimUserView> {
        let stored = self.scim_users.lock().unwrap().clone();
        let members = self.members.lock().unwrap().clone();
        let mut users = stored;
        for member in members {
            if let Some(user) = users.iter_mut().find(|user| user.user_id == member.user_id) {
                user.user_name = member.email.clone();
                user.display_name = member.display_name.clone();
                user.role = member.role;
                user.active = true;
            } else {
                users.push(ScimUserView {
                    user_id: member.user_id,
                    external_id: None,
                    user_name: member.email,
                    display_name: member.display_name,
                    role: member.role,
                    active: true,
                    created_at: member.created_at,
                    updated_at: member.created_at,
                });
            }
        }
        users
    }

    fn ensure_deletions_allowed(&self) -> Result<(), StoreError> {
        if self.space_settings.lock().unwrap().legal_hold {
            return Err(StoreError::Conflict(
                "legal hold is active; disable it before deleting workspace data".to_owned(),
            ));
        }
        Ok(())
    }

    fn with_session(self, id: SessionId) -> Self {
        self.with_session_view(SessionView {
            id,
            title: "seeded".to_owned(),
            pinned: false,
            archived: false,
            temporary: false,
            group_chat: false,
            project_id: None,
            created_at: timestamp(),
            updated_at: timestamp(),
        })
    }

    fn with_session_view(self, view: SessionView) -> Self {
        self.sessions.lock().unwrap().push(view);
        self
    }

    fn with_messages(self, messages: Vec<Message>) -> Self {
        self.messages.lock().unwrap().extend(messages);
        self
    }

    fn with_project(self, id: ProjectId, name: &str) -> Self {
        self.projects.lock().unwrap().push(ProjectView {
            id,
            name: name.to_owned(),
            instructions: String::new(),
            default_model: None,
            repository_url: None,
            visibility: "space".to_owned(),
            created_by_user_id: None,
            role: "owner".to_owned(),
            created_at: timestamp(),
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

    fn with_usage(self, usage: UsageView) -> Self {
        *self.usage.lock().unwrap() = usage;
        self
    }

    fn with_runs_today(self, runs: i64) -> Self {
        *self.runs_today.lock().unwrap() = runs;
        self
    }

    fn with_user_runs_today(self, user_id: UserId, runs: i64) -> Self {
        self.user_runs_today.lock().unwrap().insert(user_id, runs);
        self
    }

    fn without_byok(self) -> Self {
        Self {
            byok: false,
            ..self
        }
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

    fn with_collection(self, id: CollectionId, name: &str) -> Self {
        self.collections.lock().unwrap().push(CollectionView {
            id,
            project_id: None,
            name: name.to_owned(),
            created_at: timestamp(),
        });
        self
    }

    fn with_document(self, id: DocumentId, name: &str) -> Self {
        self.documents.lock().unwrap().push(DocumentView {
            id,
            collection_id: Some(collection_id()),
            name: name.to_owned(),
            mime: "text/plain".to_owned(),
            byte_size: 11,
            object_key: None,
            status: DocumentStatus::Pending,
            error: None,
            created_at: timestamp(),
        });
        self
    }

    fn with_computer(self, id: ComputerId, name: &str, state: ComputerState) -> Self {
        self.computers.lock().unwrap().push(ComputerView {
            id,
            name: name.to_owned(),
            state,
            image: lanting_computer::DEFAULT_IMAGE.to_owned(),
            cpu_limit: 2,
            memory_mb: 2048,
            expires_at: Some(timestamp()),
            created_at: timestamp(),
        });
        self
    }

    fn with_computer_quota_reached(self) -> Self {
        Self {
            computer_quota_reached: true,
            ..self
        }
    }

    fn with_approval(self, run_id: RunId) -> Self {
        self.approvals.lock().unwrap().push(ApprovalView {
            id: approval_id(),
            run_id,
            tool_call_id: "call-1".to_owned(),
            tool_name: "computer_exec".to_owned(),
            args: json!({"command": "pwd"}),
            status: ApprovalStatus::Pending,
            created_at: timestamp(),
            decided_at: None,
        });
        self
    }

    fn with_hit(self, hit: SearchHitView) -> Self {
        self.hits.lock().unwrap().push(hit);
        self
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
        filter: SessionFilter,
    ) -> Result<Vec<SessionView>, StoreError> {
        let want_archived = filter.archived.unwrap_or(false);
        let limit = filter.limit.clamp(1, 200) as usize;
        let offset = filter.offset.max(0) as usize;
        let sessions = self.sessions.lock().unwrap();
        let locked = self.locked_sessions.lock().unwrap();
        Ok(sessions
            .iter()
            .filter(|session| !session.temporary)
            .filter(|session| !locked.contains(&session.id))
            .filter(|session| session.archived == want_archived)
            .filter(|session| {
                filter
                    .project_id
                    .is_none_or(|project| session.project_id == Some(project))
            })
            .skip(offset)
            .take(limit)
            .cloned()
            .collect())
    }

    async fn create_session(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        input: CreateSessionInput<'_>,
    ) -> Result<SessionView, StoreError> {
        let view = SessionView {
            id: session_id(),
            title: input.title.to_owned(),
            pinned: false,
            archived: false,
            temporary: input.temporary,
            group_chat: input.group_chat,
            project_id: input.project_id,
            created_at: timestamp(),
            updated_at: timestamp(),
        };
        self.sessions.lock().unwrap().push(view.clone());
        if input.group_chat {
            let members = self.members.lock().unwrap().clone();
            let mut participants = self.participants.lock().unwrap();
            let make = |user_id: UserId, role: &str| {
                let member = members.iter().find(|member| member.user_id == user_id);
                (
                    view.id,
                    SessionParticipantView {
                        user_id,
                        display_name: member
                            .map(|member| member.display_name.clone())
                            .unwrap_or_else(|| user_id.to_string()),
                        email: member
                            .map(|member| member.email.clone())
                            .unwrap_or_else(|| format!("{user_id}@example.invalid")),
                        role: role.to_owned(),
                    },
                )
            };
            participants.push(make(input.created_by_user_id, "owner"));
            for user_id in input.participant_user_ids {
                if *user_id != input.created_by_user_id
                    && !participants
                        .iter()
                        .any(|(session, item)| *session == view.id && item.user_id == *user_id)
                {
                    participants.push(make(*user_id, "member"));
                }
            }
        }
        Ok(view)
    }

    async fn update_session(
        &self,
        _tenant_id: TenantId,
        session_id: SessionId,
        patch: SessionPatch,
    ) -> Result<SessionView, StoreError> {
        let mut sessions = self.sessions.lock().unwrap();
        let session = sessions
            .iter_mut()
            .find(|session| session.id == session_id)
            .ok_or_else(|| StoreError::not_found("session", session_id))?;
        if let Some(title) = patch.title {
            session.title = title;
        }
        if let Some(pinned) = patch.pinned {
            session.pinned = pinned;
        }
        if let Some(archived) = patch.archived {
            session.archived = archived;
        }
        if let Some(project_id) = patch.project_id {
            session.project_id = project_id;
        }
        session.updated_at = timestamp();
        Ok(session.clone())
    }

    async fn get_session_draft(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        session_id: SessionId,
        user_id: UserId,
    ) -> Result<SessionDraftView, StoreError> {
        if !self
            .sessions
            .lock()
            .unwrap()
            .iter()
            .any(|session| session.id == session_id)
        {
            return Err(StoreError::not_found("session", session_id));
        }
        let drafts = self.drafts.lock().unwrap();
        let stored = drafts.get(&(session_id, user_id));
        Ok(SessionDraftView {
            session_id,
            text: stored.map(|(text, _)| text.clone()).unwrap_or_default(),
            updated_at: stored.map(|(_, updated_at)| *updated_at),
        })
    }

    async fn save_session_draft(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        session_id: SessionId,
        user_id: UserId,
        text: &str,
    ) -> Result<SessionDraftView, StoreError> {
        if !self
            .sessions
            .lock()
            .unwrap()
            .iter()
            .any(|session| session.id == session_id)
        {
            return Err(StoreError::not_found("session", session_id));
        }
        let mut drafts = self.drafts.lock().unwrap();
        if text.is_empty() {
            drafts.remove(&(session_id, user_id));
            return Ok(SessionDraftView {
                session_id,
                text: String::new(),
                updated_at: None,
            });
        }
        let updated_at = timestamp();
        drafts.insert((session_id, user_id), (text.to_owned(), updated_at));
        Ok(SessionDraftView {
            session_id,
            text: text.to_owned(),
            updated_at: Some(updated_at),
        })
    }

    async fn delete_session(
        &self,
        _tenant_id: TenantId,
        session_id: SessionId,
    ) -> Result<(), StoreError> {
        if !self.session_accessible(session_id) {
            return Err(StoreError::not_found("session", session_id));
        }
        self.ensure_deletions_allowed()?;
        let mut sessions = self.sessions.lock().unwrap();
        let before = sessions.len();
        sessions.retain(|session| session.id != session_id);
        if sessions.len() == before {
            return Err(StoreError::not_found("session", session_id));
        }
        Ok(())
    }

    async fn bulk_sessions(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        input: SessionBulkInput,
    ) -> Result<SessionBulkResultView, StoreError> {
        match (input.action, input.target_project_id) {
            (SessionBulkAction::Move, Some(target_project_id)) => {
                if let Some(project_id) = target_project_id {
                    let Some((_, role)) = self.project_role(project_id) else {
                        return Err(StoreError::not_found("project", project_id));
                    };
                    if role == "viewer" {
                        return Err(StoreError::not_found("project", project_id));
                    }
                }
            }
            (SessionBulkAction::Move, None) => {
                return Err(StoreError::Conflict(
                    "target_project_id is required for move".to_owned(),
                ));
            }
            (_, Some(_)) => {
                return Err(StoreError::Conflict(
                    "target_project_id is only valid for move".to_owned(),
                ));
            }
            (_, None) => {}
        }
        if input.action == SessionBulkAction::Delete {
            self.ensure_deletions_allowed()?;
        }
        let explicit = input.session_ids.is_some();
        let requested = input
            .session_ids
            .map(|ids| ids.into_iter().collect::<HashSet<_>>());
        if requested
            .as_ref()
            .is_some_and(|ids| !ids.iter().all(|id| self.session_accessible(*id)))
        {
            return Err(StoreError::not_found("session", "selection"));
        }
        let mut sessions = self.sessions.lock().unwrap();
        let locked = self.locked_sessions.lock().unwrap().clone();
        if let Some(ids) = &requested
            && !ids.is_empty()
            && !ids
                .iter()
                .all(|id| sessions.iter().any(|session| session.id == *id))
        {
            return Err(StoreError::not_found("session", "selection"));
        }
        if requested.as_ref().is_some_and(|ids| !ids.is_empty()) {
            let ids = requested.unwrap();
            if input.action == SessionBulkAction::Delete {
                let before = sessions.len();
                sessions.retain(|session| !ids.contains(&session.id));
                return Ok(SessionBulkResultView {
                    action: input.action,
                    affected: (before - sessions.len()) as u64,
                });
            }
            if input.action == SessionBulkAction::Move {
                let target_project_id = input.target_project_id.unwrap();
                let mut affected = 0_u64;
                for session in sessions
                    .iter_mut()
                    .filter(|session| ids.contains(&session.id))
                {
                    session.project_id = target_project_id;
                    session.updated_at = timestamp();
                    affected += 1;
                }
                return Ok(SessionBulkResultView {
                    action: input.action,
                    affected,
                });
            }
            let mut affected = 0_u64;
            for session in sessions
                .iter_mut()
                .filter(|session| ids.contains(&session.id))
            {
                match input.action {
                    SessionBulkAction::Archive => session.archived = true,
                    SessionBulkAction::Unarchive => session.archived = false,
                    SessionBulkAction::Pin => session.pinned = true,
                    SessionBulkAction::Unpin => session.pinned = false,
                    SessionBulkAction::Delete => {}
                    SessionBulkAction::Move => unreachable!("move is handled above"),
                }
                session.updated_at = timestamp();
                affected += 1;
            }
            return Ok(SessionBulkResultView {
                action: input.action,
                affected,
            });
        }
        if explicit {
            return Err(StoreError::not_found("session", "selection"));
        }
        if input.action == SessionBulkAction::Delete {
            let before = sessions.len();
            sessions.retain(|session| {
                session.temporary
                    || session.group_chat
                    || input
                        .project_id
                        .is_some_and(|project_id| session.project_id != Some(project_id))
            });
            return Ok(SessionBulkResultView {
                action: input.action,
                affected: (before - sessions.len()) as u64,
            });
        }
        if input.action == SessionBulkAction::Move {
            let target_project_id = input.target_project_id.unwrap();
            let mut affected = 0_u64;
            for session in sessions.iter_mut().filter(|session| {
                !session.temporary
                    && !session.group_chat
                    && !locked.contains(&session.id)
                    && input
                        .project_id
                        .is_none_or(|project_id| session.project_id == Some(project_id))
            }) {
                session.project_id = target_project_id;
                session.updated_at = timestamp();
                affected += 1;
            }
            return Ok(SessionBulkResultView {
                action: input.action,
                affected,
            });
        }
        let mut affected = 0_u64;
        for session in sessions.iter_mut().filter(|session| {
            !session.temporary
                && !session.group_chat
                && input
                    .project_id
                    .is_none_or(|project_id| session.project_id == Some(project_id))
        }) {
            match input.action {
                SessionBulkAction::Archive => session.archived = true,
                SessionBulkAction::Unarchive => session.archived = false,
                SessionBulkAction::Pin => session.pinned = true,
                SessionBulkAction::Unpin => session.pinned = false,
                SessionBulkAction::Delete => {}
                SessionBulkAction::Move => unreachable!("move is handled above"),
            }
            session.updated_at = timestamp();
            affected += 1;
        }
        Ok(SessionBulkResultView {
            action: input.action,
            affected,
        })
    }

    async fn get_locked_chat_pin(
        &self,
        _tenant_id: TenantId,
        _user_id: UserId,
    ) -> Result<LockedChatPinView, LockedChatError> {
        Ok(self.locked_pin_view())
    }

    async fn set_locked_chat_pin(
        &self,
        _tenant_id: TenantId,
        _user_id: UserId,
        current_pin: Option<&str>,
        new_pin: &str,
    ) -> Result<LockedChatPinView, LockedChatError> {
        if self.locked_pin.lock().unwrap().is_some() {
            let current = current_pin.ok_or(LockedChatError::CurrentPinRequired)?;
            self.verify_mock_pin(current)?;
        }
        let hash = lanting_store::locked_chat::hash_pin(new_pin)?;
        *self.locked_pin.lock().unwrap() = Some(MockLockedChatPin {
            hash,
            failed_attempts: 0,
            locked_until: None,
        });
        *self.locked_unlock.lock().unwrap() = None;
        Ok(self.locked_pin_view())
    }

    async fn remove_locked_chat_pin(
        &self,
        _tenant_id: TenantId,
        _user_id: UserId,
        pin: &str,
    ) -> Result<LockedChatPinView, LockedChatError> {
        self.verify_mock_pin(pin)?;
        *self.locked_pin.lock().unwrap() = None;
        self.locked_sessions.lock().unwrap().clear();
        *self.locked_unlock.lock().unwrap() = None;
        Ok(self.locked_pin_view())
    }

    async fn unlock_locked_chat(
        &self,
        _tenant_id: TenantId,
        _user_id: UserId,
        pin: &str,
    ) -> Result<LockedChatUnlockView, LockedChatError> {
        self.verify_mock_pin(pin)?;
        let token = format!(
            "{:032x}{:032x}",
            Uuid::new_v4().as_u128(),
            Uuid::new_v4().as_u128()
        );
        let expires_at = Utc::now() + ChronoDuration::minutes(15);
        *self.locked_unlock.lock().unwrap() = Some(MockLockedChatUnlock {
            hash: hex::encode(Sha256::digest(token.as_bytes())),
            expires_at,
        });
        Ok(LockedChatUnlockView { token, expires_at })
    }

    async fn list_locked_sessions(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        token_hash: &str,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<SessionView>, StoreError> {
        let valid = self
            .locked_unlock
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|grant| grant.hash == token_hash && grant.expires_at > Utc::now());
        if !valid {
            return Ok(Vec::new());
        }
        let sessions = self.sessions.lock().unwrap();
        let locked = self.locked_sessions.lock().unwrap();
        Ok(sessions
            .iter()
            .filter(|session| locked.contains(&session.id))
            .skip(offset.max(0) as usize)
            .take(limit.clamp(1, 200) as usize)
            .cloned()
            .collect())
    }

    async fn lock_session(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        session_id: SessionId,
    ) -> Result<SessionView, StoreError> {
        if self.locked_pin.lock().unwrap().is_none() {
            return Err(StoreError::Conflict(
                "configure a locked chat PIN before locking a conversation".to_owned(),
            ));
        }
        let session = self
            .sessions
            .lock()
            .unwrap()
            .iter()
            .find(|session| session.id == session_id && !session.temporary && !session.group_chat)
            .cloned()
            .ok_or_else(|| StoreError::not_found("session", session_id))?;
        self.locked_sessions.lock().unwrap().insert(session_id);
        Ok(session)
    }

    async fn unlock_session(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        session_id: SessionId,
    ) -> Result<SessionView, StoreError> {
        if !self.session_accessible(session_id) {
            return Err(StoreError::not_found("session", session_id));
        }
        let session = self
            .sessions
            .lock()
            .unwrap()
            .iter()
            .find(|session| session.id == session_id)
            .cloned()
            .ok_or_else(|| StoreError::not_found("session", session_id))?;
        self.locked_sessions.lock().unwrap().remove(&session_id);
        Ok(session)
    }

    async fn list_session_participants(
        &self,
        _tenant_id: TenantId,
        session_id: SessionId,
    ) -> Result<Vec<SessionParticipantView>, StoreError> {
        Ok(self
            .participants
            .lock()
            .unwrap()
            .iter()
            .filter(|(session, _)| *session == session_id)
            .map(|(_, participant)| participant.clone())
            .collect())
    }

    async fn add_session_participants(
        &self,
        _tenant_id: TenantId,
        session_id: SessionId,
        user_ids: &[UserId],
    ) -> Result<Vec<SessionParticipantView>, StoreError> {
        let members = self.members.lock().unwrap().clone();
        let mut participants = self.participants.lock().unwrap();
        for user_id in user_ids {
            if participants
                .iter()
                .any(|(session, item)| *session == session_id && item.user_id == *user_id)
            {
                continue;
            }
            let member = members.iter().find(|member| member.user_id == *user_id);
            participants.push((
                session_id,
                SessionParticipantView {
                    user_id: *user_id,
                    display_name: member
                        .map(|member| member.display_name.clone())
                        .unwrap_or_else(|| user_id.to_string()),
                    email: member
                        .map(|member| member.email.clone())
                        .unwrap_or_else(|| format!("{user_id}@example.invalid")),
                    role: "member".to_owned(),
                },
            ));
        }
        Ok(participants
            .iter()
            .filter(|(session, _)| *session == session_id)
            .map(|(_, participant)| participant.clone())
            .collect())
    }

    async fn remove_session_participant(
        &self,
        _tenant_id: TenantId,
        session_id: SessionId,
        user_id: UserId,
    ) -> Result<bool, StoreError> {
        let mut participants = self.participants.lock().unwrap();
        let before = participants.len();
        participants.retain(|(session, participant)| {
            !(*session == session_id
                && participant.user_id == user_id
                && participant.role != "owner")
        });
        Ok(participants.len() != before)
    }

    async fn list_message_authors(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        session_id: SessionId,
    ) -> Result<Vec<MessageAuthorView>, StoreError> {
        Ok(self
            .message_authors
            .lock()
            .unwrap()
            .iter()
            .filter(|(session, _)| *session == session_id)
            .map(|(_, author)| author.clone())
            .collect())
    }

    async fn append_group_message(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        session_id: SessionId,
        parts: &[Part],
        actor_user_id: UserId,
    ) -> Result<Message, StoreError> {
        let session = self
            .sessions
            .lock()
            .unwrap()
            .iter()
            .find(|session| session.id == session_id)
            .cloned()
            .ok_or_else(|| StoreError::not_found("session", session_id))?;
        if !session.group_chat {
            return Err(StoreError::Conflict(
                "messages can only be appended to group chats".to_owned(),
            ));
        }
        if !self
            .participants
            .lock()
            .unwrap()
            .iter()
            .any(|(session, participant)| {
                *session == session_id && participant.user_id == actor_user_id
            })
        {
            return Err(StoreError::Conflict(
                "user is not a participant in this group chat".to_owned(),
            ));
        }
        let message = Message {
            id: MessageId::new(Uuid::new_v4()),
            session_id,
            role: lanting_types::Role::User,
            parts: parts.to_vec(),
            run_id: None,
            created_at: Utc::now(),
        };
        self.messages.lock().unwrap().push(message.clone());
        self.message_authors.lock().unwrap().push((
            session_id,
            MessageAuthorView {
                message_id: message.id,
                user_id: actor_user_id,
            },
        ));
        Ok(message)
    }

    async fn list_session_read_cursors(
        &self,
        _tenant_id: TenantId,
        session_id: SessionId,
    ) -> Result<Vec<SessionReadCursorView>, StoreError> {
        Ok(self
            .read_cursors
            .lock()
            .unwrap()
            .iter()
            .filter(|(session, _)| *session == session_id)
            .map(|(_, cursor)| cursor.clone())
            .collect())
    }

    async fn mark_session_read(
        &self,
        _tenant_id: TenantId,
        session_id: SessionId,
        user_id: UserId,
        message_id: MessageId,
    ) -> Result<SessionReadCursorView, StoreError> {
        if !self
            .participants
            .lock()
            .unwrap()
            .iter()
            .any(|(session, participant)| *session == session_id && participant.user_id == user_id)
        {
            return Err(StoreError::not_found("participant", user_id));
        }
        let messages = self.messages.lock().unwrap();
        let target_index = messages
            .iter()
            .position(|message| message.session_id == session_id && message.id == message_id)
            .ok_or_else(|| StoreError::not_found("message", message_id))?;
        drop(messages);

        let mut cursors = self.read_cursors.lock().unwrap();
        if let Some((_, current)) = cursors
            .iter_mut()
            .find(|(session, cursor)| *session == session_id && cursor.user_id == user_id)
        {
            let current_index = self
                .messages
                .lock()
                .unwrap()
                .iter()
                .position(|message| message.id == current.last_read_message_id)
                .unwrap_or(0);
            if target_index >= current_index {
                current.last_read_message_id = message_id;
                current.read_at = Utc::now();
            }
            return Ok(current.clone());
        }

        let cursor = SessionReadCursorView {
            user_id,
            last_read_message_id: message_id,
            read_at: Utc::now(),
        };
        cursors.push((session_id, cursor.clone()));
        Ok(cursor)
    }

    async fn list_messages(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        session_id: SessionId,
        limit: i64,
    ) -> Result<Vec<Message>, StoreError> {
        if !self.session_accessible(session_id) {
            return Err(StoreError::not_found("session", session_id));
        }
        let messages = self.messages.lock().unwrap();
        let filtered: Vec<Message> = messages
            .iter()
            .filter(|message| message.session_id == session_id)
            .cloned()
            .collect();
        let limit = limit.clamp(1, 500) as usize;
        let skip = filtered.len().saturating_sub(limit);
        Ok(filtered.into_iter().skip(skip).collect())
    }

    async fn list_messages_before(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        session_id: SessionId,
        before_message_id: MessageId,
        limit: i64,
    ) -> Result<Vec<Message>, StoreError> {
        if !self.session_accessible(session_id) {
            return Err(StoreError::not_found("session", session_id));
        }
        let messages = self.messages.lock().unwrap();
        let filtered: Vec<Message> = messages
            .iter()
            .filter(|message| message.session_id == session_id)
            .cloned()
            .collect();
        let position = filtered
            .iter()
            .position(|message| message.id == before_message_id)
            .ok_or_else(|| StoreError::not_found("message", before_message_id))?;
        let limit = limit.clamp(1, 500) as usize;
        let start = position.saturating_sub(limit);
        Ok(filtered[start..position].to_vec())
    }

    async fn list_session_turns(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        session_id: SessionId,
        before_message_id: Option<MessageId>,
        limit: i64,
    ) -> Result<SessionTurnPageView, StoreError> {
        if !self.session_accessible(session_id) {
            return Err(StoreError::not_found("session", session_id));
        }
        let messages = self.messages.lock().unwrap();
        let turns: Vec<&Message> = messages
            .iter()
            .filter(|message| {
                message.session_id == session_id
                    && matches!(message.role, lanting_types::Role::User)
            })
            .collect();
        let total = turns.len() as i64;
        let end = match before_message_id {
            Some(message_id) => turns
                .iter()
                .position(|message| message.id == message_id)
                .ok_or_else(|| StoreError::not_found("turn", message_id))?,
            None => turns.len(),
        };
        let start = end.saturating_sub(limit.clamp(1, 500) as usize);
        let views = turns[start..end]
            .iter()
            .enumerate()
            .map(|(offset, message)| {
                let text = message
                    .parts
                    .iter()
                    .find_map(|part| match part {
                        Part::Text { text } => Some(text.trim()),
                        _ => None,
                    })
                    .filter(|text| !text.is_empty())
                    .unwrap_or("附件消息");
                let preview = if text.chars().count() > 80 {
                    format!("{}…", text.chars().take(79).collect::<String>())
                } else {
                    text.to_owned()
                };
                SessionTurnView {
                    number: (start + offset + 1) as i64,
                    message_id: message.id,
                    preview,
                    created_at: message.created_at,
                }
            })
            .collect();
        Ok(SessionTurnPageView {
            total,
            turns: views,
        })
    }

    async fn predict_session_message(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        session_id: SessionId,
        model: Option<&str>,
    ) -> Result<PredictionView, PredictionError> {
        let messages: Vec<Message> = self
            .messages
            .lock()
            .unwrap()
            .iter()
            .filter(|message| message.session_id == session_id)
            .cloned()
            .collect();
        let selector = model
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(DEFAULT_MODEL)
            .to_owned();
        let suggestion = if messages
            .last()
            .is_some_and(|message| message.role == lanting_types::Role::Assistant)
            && !prediction_transcript(&messages).trim().is_empty()
        {
            mock_prediction(&messages)
        } else {
            None
        };
        Ok(PredictionView {
            suggestion,
            model: selector,
        })
    }

    async fn export_session(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        session_id: SessionId,
    ) -> Result<SessionExportData, StoreError> {
        let session = self
            .sessions
            .lock()
            .unwrap()
            .iter()
            .find(|session| session.id == session_id)
            .cloned()
            .ok_or_else(|| StoreError::not_found("session", session_id))?;
        let messages = self
            .messages
            .lock()
            .unwrap()
            .iter()
            .filter(|message| message.session_id == session_id)
            .cloned()
            .collect();
        Ok(SessionExportData { session, messages })
    }

    async fn search_compliance(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        filter: ComplianceSearchFilter,
    ) -> Result<ComplianceExportView, StoreError> {
        let needle = filter.query.as_ref().map(|value| value.to_lowercase());
        let messages = self.messages.lock().unwrap().clone();
        let mut sessions = self.sessions.lock().unwrap().clone();
        sessions.sort_by(|left, right| {
            right
                .updated_at
                .cmp(&left.updated_at)
                .then_with(|| right.id.to_string().cmp(&left.id.to_string()))
        });
        let conversations = sessions
            .into_iter()
            .filter(|session| {
                filter
                    .session_id
                    .is_none_or(|session_id| session.id == session_id)
            })
            .filter(|session| filter.from.is_none_or(|from| session.updated_at >= from))
            .filter(|session| filter.to.is_none_or(|to| session.updated_at < to))
            .filter(|session| {
                if filter.user_id.is_some() {
                    return false;
                }
                let Some(needle) = &needle else {
                    return true;
                };
                session.title.to_lowercase().contains(needle)
                    || messages
                        .iter()
                        .filter(|message| message.session_id == session.id)
                        .any(|message| {
                            serde_json::to_string(&message.parts)
                                .unwrap_or_default()
                                .to_lowercase()
                                .contains(needle)
                        })
            })
            .take(filter.limit.clamp(1, 200) as usize)
            .map(|session| ComplianceConversationView {
                id: session.id,
                title: session.title,
                project_id: session.project_id,
                temporary: session.temporary,
                group_chat: session.group_chat,
                branched: false,
                created_by_user_id: None,
                created_by_email: None,
                created_by_display_name: None,
                created_at: session.created_at,
                updated_at: session.updated_at,
                messages: messages
                    .iter()
                    .filter(|message| message.session_id == session.id)
                    .map(|message| ComplianceMessageView {
                        id: message.id,
                        role: message.role,
                        parts: message.parts.clone(),
                        run_id: message.run_id,
                        created_by_user_id: None,
                        created_by_email: None,
                        created_by_display_name: None,
                        created_at: message.created_at,
                    })
                    .collect(),
            })
            .collect::<Vec<_>>();
        Ok(ComplianceExportView {
            exported_at: timestamp(),
            tenant_id: tenant_id(),
            space_id: space_id(),
            legal_hold: self.space_settings.lock().unwrap().legal_hold,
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

    async fn search_sessions(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        filter: SessionFilter,
        query: &str,
    ) -> Result<Vec<SessionView>, StoreError> {
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let needle = query.to_lowercase();
        let want_archived = filter.archived.unwrap_or(false);
        let limit = filter.limit.clamp(1, 200) as usize;
        let offset = filter.offset.max(0) as usize;
        let sessions = self.sessions.lock().unwrap();
        let locked = self.locked_sessions.lock().unwrap();
        let message_sessions: Vec<SessionId> = self
            .messages
            .lock()
            .unwrap()
            .iter()
            .filter(|message| {
                message.parts.iter().any(|part| match part {
                    Part::Text { text } | Part::Attachment { text, .. } => {
                        text.to_lowercase().contains(&needle)
                    }
                    _ => false,
                })
            })
            .map(|message| message.session_id)
            .collect();
        Ok(sessions
            .iter()
            .filter(|session| !session.temporary)
            .filter(|session| !locked.contains(&session.id))
            .filter(|session| session.archived == want_archived)
            .filter(|session| {
                filter
                    .project_id
                    .is_none_or(|project| session.project_id == Some(project))
            })
            .filter(|session| {
                session.title.to_lowercase().contains(&needle)
                    || message_sessions.contains(&session.id)
            })
            .skip(offset)
            .take(limit)
            .cloned()
            .collect())
    }

    async fn search_workspace(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        query: &str,
        limit: i64,
    ) -> Result<WorkspaceSearchView, StoreError> {
        let query = query.trim();
        let limit = limit.clamp(1, 20) as usize;
        if query.is_empty() {
            return Ok(WorkspaceSearchView::default());
        }
        let needle = query.to_lowercase();
        let message_sessions: HashSet<SessionId> = self
            .messages
            .lock()
            .unwrap()
            .iter()
            .filter(|message| {
                message.parts.iter().any(|part| match part {
                    Part::Text { text } | Part::Attachment { text, .. } => {
                        text.to_lowercase().contains(&needle)
                    }
                    _ => false,
                })
            })
            .map(|message| message.session_id)
            .collect();
        let mut sessions: Vec<SessionView> = self
            .sessions
            .lock()
            .unwrap()
            .iter()
            .filter(|session| !session.temporary)
            .filter(|session| {
                session.title.to_lowercase().contains(&needle)
                    || message_sessions.contains(&session.id)
            })
            .cloned()
            .collect();
        sessions.sort_by_key(|session| std::cmp::Reverse(session.updated_at));
        sessions.truncate(limit);

        let projects = self
            .projects
            .lock()
            .unwrap()
            .iter()
            .filter(|project| {
                project.name.to_lowercase().contains(&needle)
                    || project.instructions.to_lowercase().contains(&needle)
            })
            .take(limit)
            .cloned()
            .collect();
        let artifacts = self
            .artifacts
            .lock()
            .unwrap()
            .iter()
            .filter(|artifact| {
                artifact.title.to_lowercase().contains(&needle)
                    || artifact.content.to_lowercase().contains(&needle)
                    || artifact.language.to_lowercase().contains(&needle)
            })
            .take(limit)
            .cloned()
            .collect();
        let files = self
            .user_files
            .lock()
            .unwrap()
            .iter()
            .filter(|file| {
                file.name.to_lowercase().contains(&needle)
                    || file.mime.to_lowercase().contains(&needle)
                    || file.kind.to_lowercase().contains(&needle)
            })
            .take(limit)
            .cloned()
            .collect();
        let documents = self
            .documents
            .lock()
            .unwrap()
            .iter()
            .filter(|document| {
                document.name.to_lowercase().contains(&needle)
                    || document.mime.to_lowercase().contains(&needle)
            })
            .take(limit)
            .cloned()
            .collect();
        let knowledge = self
            .hits
            .lock()
            .unwrap()
            .iter()
            .filter(|hit| {
                hit.document_name.to_lowercase().contains(&needle)
                    || hit.content.to_lowercase().contains(&needle)
            })
            .take(limit)
            .cloned()
            .collect();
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

    async fn create_run(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        session_id: SessionId,
        parts: &[Part],
        options: RunOptions,
    ) -> Result<RunView, StoreError> {
        let actor = options.actor_user_id;
        let agent_id = options.agent_id;
        if let Some(selections) = options
            .budget
            .as_ref()
            .and_then(|budget| budget.get("mcp_accounts"))
            .and_then(Value::as_object)
        {
            let user_id = actor.ok_or_else(|| {
                StoreError::Conflict("MCP account overrides require a user".to_owned())
            })?;
            let connections = self.mcp_oauth_connections.lock().unwrap();
            for (server_id, connection_id) in selections {
                let server_id: McpServerId = server_id
                    .parse()
                    .map_err(|_| StoreError::Conflict("invalid MCP server".to_owned()))?;
                let connection_id = connection_id
                    .as_str()
                    .and_then(|value| value.parse::<Uuid>().ok())
                    .ok_or_else(|| StoreError::Conflict("invalid MCP account".to_owned()))?;
                if !connections
                    .get(&(server_id, user_id))
                    .is_some_and(|accounts| {
                        accounts.iter().any(|account| account.id == connection_id)
                    })
                {
                    return Err(StoreError::not_found("mcp_oauth_connection", connection_id));
                }
            }
        }
        *self.last_run_options.lock().unwrap() = Some(options);
        self.record_agent_store_run(agent_id);
        let view = RunView {
            id: run_id(),
            session_id,
            status: RunStatus::Queued,
            created_at: timestamp(),
        };
        self.runs.lock().unwrap().push(view.clone());
        let message_id = MessageId::new(Uuid::new_v4());
        self.messages.lock().unwrap().push(Message {
            id: message_id,
            session_id,
            role: lanting_types::Role::User,
            parts: parts.to_vec(),
            run_id: Some(view.id),
            created_at: timestamp(),
        });
        if let Some(user_id) = actor {
            self.message_authors.lock().unwrap().push((
                session_id,
                MessageAuthorView {
                    message_id,
                    user_id,
                },
            ));
        }
        Ok(view)
    }

    async fn create_branch(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        session_id: SessionId,
        before_message_id: Option<MessageId>,
        parts: &[Part],
        options: RunOptions,
    ) -> Result<SessionBranchView, StoreError> {
        let actor = options.actor_user_id;
        let agent_id = options.agent_id;
        *self.last_run_options.lock().unwrap() = Some(options);
        self.record_agent_store_run(agent_id);
        let source = self
            .sessions
            .lock()
            .unwrap()
            .iter()
            .find(|session| session.id == session_id)
            .cloned()
            .ok_or_else(|| StoreError::not_found("session", session_id))?;
        let anchor_index = before_message_id.map(|id| {
            self.messages
                .lock()
                .unwrap()
                .iter()
                .position(|message| message.session_id == session_id && message.id == id)
        });
        let copied: Vec<Message> = match anchor_index {
            Some(Some(index)) => self
                .messages
                .lock()
                .unwrap()
                .iter()
                .filter(|message| message.session_id == session_id)
                .take(index)
                .cloned()
                .collect(),
            Some(None) => return Err(StoreError::not_found("message", before_message_id.unwrap())),
            None => self
                .messages
                .lock()
                .unwrap()
                .iter()
                .filter(|message| message.session_id == session_id)
                .cloned()
                .collect(),
        };
        let branch = SessionView {
            id: SessionId::new(Uuid::new_v4()),
            title: source.title,
            pinned: false,
            archived: false,
            temporary: source.temporary,
            group_chat: source.group_chat,
            project_id: source.project_id,
            created_at: timestamp(),
            updated_at: timestamp(),
        };
        self.sessions.lock().unwrap().push(branch.clone());
        if source.group_chat {
            let mut participants = self.participants.lock().unwrap();
            let copied_participants: Vec<_> = participants
                .iter()
                .filter(|(session, _)| *session == session_id)
                .map(|(_, participant)| (branch.id, participant.clone()))
                .collect();
            participants.extend(copied_participants);
        }
        let run = RunView {
            id: RunId::new(Uuid::new_v4()),
            session_id: branch.id,
            status: RunStatus::Queued,
            created_at: timestamp(),
        };
        self.runs.lock().unwrap().push(run.clone());
        let replacement_id = MessageId::new(Uuid::new_v4());
        {
            let mut messages = self.messages.lock().unwrap();
            for message in copied {
                messages.push(Message {
                    id: MessageId::new(Uuid::new_v4()),
                    session_id: branch.id,
                    role: message.role,
                    parts: message.parts,
                    run_id: None,
                    created_at: message.created_at,
                });
            }
            messages.push(Message {
                id: replacement_id,
                session_id: branch.id,
                role: lanting_types::Role::User,
                parts: parts.to_vec(),
                run_id: Some(run.id),
                created_at: timestamp(),
            });
        }
        if let Some(user_id) = actor {
            self.message_authors.lock().unwrap().push((
                branch.id,
                MessageAuthorView {
                    message_id: replacement_id,
                    user_id,
                },
            ));
        }
        Ok(SessionBranchView {
            session: branch,
            run,
        })
    }

    async fn session_family(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        session_id: SessionId,
    ) -> Result<Vec<SessionFamilyView>, StoreError> {
        if !self.session_accessible(session_id) {
            return Err(StoreError::not_found("session", session_id));
        }
        let sessions = self.sessions.lock().unwrap();
        let session = sessions
            .iter()
            .find(|session| session.id == session_id)
            .cloned()
            .ok_or_else(|| StoreError::not_found("session", session_id))?;
        Ok(vec![SessionFamilyView {
            id: session.id,
            title: session.title,
            parent_session_id: None,
            branch_point_message_id: None,
            branch_point_index: None,
            created_at: session.created_at,
            updated_at: session.updated_at,
        }])
    }

    async fn list_message_feedback(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        session_id: SessionId,
        _user_id: UserId,
    ) -> Result<Vec<MessageFeedbackView>, StoreError> {
        let message_ids: Vec<MessageId> = self
            .messages
            .lock()
            .unwrap()
            .iter()
            .filter(|message| message.session_id == session_id)
            .map(|message| message.id)
            .collect();
        Ok(self
            .feedback
            .lock()
            .unwrap()
            .iter()
            .filter(|feedback| message_ids.contains(&feedback.message_id))
            .cloned()
            .collect())
    }

    async fn set_message_feedback(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        message_id: MessageId,
        _user_id: UserId,
        rating: Option<i16>,
        reason: &str,
    ) -> Result<Option<MessageFeedbackView>, StoreError> {
        if !self
            .messages
            .lock()
            .unwrap()
            .iter()
            .any(|message| message.id == message_id)
        {
            return Err(StoreError::not_found("message", message_id));
        }
        let mut feedback = self.feedback.lock().unwrap();
        feedback.retain(|item| item.message_id != message_id);
        let Some(rating) = rating else {
            return Ok(None);
        };
        let view = MessageFeedbackView {
            message_id,
            rating: if rating > 0 { "up" } else { "down" }.to_owned(),
            reason: reason.to_owned(),
            updated_at: timestamp(),
        };
        feedback.push(view.clone());
        Ok(Some(view))
    }

    async fn create_session_share(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        session_id: SessionId,
        _user_id: UserId,
        token_hash: &str,
        expires_at: Option<DateTime<Utc>>,
    ) -> Result<SessionShareView, StoreError> {
        let session = self
            .sessions
            .lock()
            .unwrap()
            .iter()
            .find(|session| session.id == session_id)
            .cloned()
            .ok_or_else(|| StoreError::not_found("session", session_id))?;
        if session.temporary {
            return Err(StoreError::Conflict(
                "temporary chats cannot be shared".to_owned(),
            ));
        }
        let view = SessionShareView {
            id: Uuid::new_v4(),
            session_id,
            expires_at,
            revoked_at: None,
            created_at: timestamp(),
        };
        self.shares
            .lock()
            .unwrap()
            .push((view.clone(), token_hash.to_owned()));
        Ok(view)
    }

    async fn list_session_shares(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        session_id: SessionId,
    ) -> Result<Vec<SessionShareView>, StoreError> {
        Ok(self
            .shares
            .lock()
            .unwrap()
            .iter()
            .filter(|(share, _)| share.session_id == session_id)
            .map(|(share, _)| share.clone())
            .collect())
    }

    async fn revoke_session_share(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        share_id: Uuid,
    ) -> Result<SessionShareView, StoreError> {
        let mut shares = self.shares.lock().unwrap();
        let (share, _) = shares
            .iter_mut()
            .find(|(share, _)| share.id == share_id)
            .ok_or_else(|| StoreError::not_found("session_share", share_id))?;
        share.revoked_at = Some(timestamp());
        Ok(share.clone())
    }

    async fn public_session_share(
        &self,
        token_hash: &str,
    ) -> Result<Option<PublicSessionShareView>, StoreError> {
        let Some((share, _)) = self
            .shares
            .lock()
            .unwrap()
            .iter()
            .find(|(share, hash)| {
                hash == token_hash
                    && share.revoked_at.is_none()
                    && share.expires_at.is_none_or(|expiry| expiry > Utc::now())
            })
            .cloned()
        else {
            return Ok(None);
        };
        let Some(session) = self
            .sessions
            .lock()
            .unwrap()
            .iter()
            .find(|session| session.id == share.session_id && !session.temporary)
            .cloned()
        else {
            return Ok(None);
        };
        let messages = self
            .messages
            .lock()
            .unwrap()
            .iter()
            .filter(|message| message.session_id == session.id)
            .filter_map(|message| {
                let role = match message.role {
                    lanting_types::Role::User => "user",
                    lanting_types::Role::Assistant => "assistant",
                    _ => return None,
                };
                let text = message
                    .parts
                    .iter()
                    .filter_map(|part| match part {
                        Part::Text { text } | Part::Attachment { text, .. } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n\n");
                (!text.trim().is_empty()).then(|| PublicShareMessage {
                    role: role.to_owned(),
                    text,
                    created_at: message.created_at,
                })
            })
            .collect();
        Ok(Some(PublicSessionShareView {
            title: session.title,
            created_at: session.created_at,
            messages,
        }))
    }

    async fn fork_session_share(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        token_hash: &str,
    ) -> Result<Option<SessionView>, StoreError> {
        let Some(shared) = self.public_session_share(token_hash).await? else {
            return Ok(None);
        };
        let session = SessionView {
            id: SessionId::new(Uuid::new_v4()),
            title: shared.title,
            pinned: false,
            archived: false,
            temporary: false,
            group_chat: false,
            project_id: None,
            created_at: timestamp(),
            updated_at: timestamp(),
        };
        self.sessions.lock().unwrap().push(session.clone());
        let mut messages = self.messages.lock().unwrap();
        for message in shared.messages {
            messages.push(Message {
                id: MessageId::new(Uuid::new_v4()),
                session_id: session.id,
                role: if message.role == "user" {
                    lanting_types::Role::User
                } else {
                    lanting_types::Role::Assistant
                },
                parts: vec![Part::Text { text: message.text }],
                run_id: None,
                created_at: message.created_at,
            });
        }
        Ok(Some(session))
    }

    async fn generated_media(
        &self,
        token_hash: &str,
    ) -> Result<Option<GeneratedMediaContent>, StoreError> {
        Ok(self
            .media
            .lock()
            .unwrap()
            .iter()
            .find(|(hash, _)| hash == token_hash)
            .map(|(_, media)| media.clone()))
    }

    async fn list_tasks(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
    ) -> Result<Vec<ScheduledTaskView>, StoreError> {
        Ok(self.tasks.lock().unwrap().clone())
    }

    async fn create_task(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        input: NewTaskInput,
    ) -> Result<ScheduledTaskView, StoreError> {
        let view = ScheduledTaskView {
            id: Uuid::new_v4(),
            name: input.name,
            prompt: input.prompt,
            model: input.model,
            project_id: input.project_id,
            session_id: input.session_id,
            agent_id: input.agent_id,
            interval_minutes: input.interval_minutes,
            schedule_kind: input.schedule_kind.clone(),
            source_kind: input.source_kind,
            timezone: input.timezone,
            run_time: input.run_time.map(|time| time.format("%H:%M").to_string()),
            weekdays: input.weekdays,
            day_of_month: input.day_of_month,
            run_at: input.run_at,
            enabled: input.enabled,
            last_run_at: None,
            next_run_at: if input.schedule_kind == "webhook" {
                None
            } else {
                input.run_at.or_else(|| {
                    input
                        .interval_minutes
                        .map(|minutes| timestamp() + chrono::Duration::minutes(i64::from(minutes)))
                        .or_else(|| Some(timestamp() + chrono::Duration::days(1)))
                })
            },
            last_run_id: None,
            webhook_configured: false,
            webhook_last_triggered_at: None,
            created_at: timestamp(),
            updated_at: timestamp(),
        };
        self.tasks.lock().unwrap().push(view.clone());
        Ok(view)
    }

    async fn update_task(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        task_id: Uuid,
        patch: TaskPatch,
    ) -> Result<ScheduledTaskView, StoreError> {
        let mut tasks = self.tasks.lock().unwrap();
        let task = tasks
            .iter_mut()
            .find(|task| task.id == task_id)
            .ok_or_else(|| StoreError::not_found("scheduled_task", task_id))?;
        if let Some(name) = patch.name {
            task.name = name;
        }
        if let Some(prompt) = patch.prompt {
            task.prompt = prompt;
        }
        if let Some(model) = patch.model {
            task.model = model;
        }
        if let Some(agent_id) = patch.agent_id {
            task.agent_id = agent_id;
        }
        if let Some(kind) = patch.schedule_kind {
            task.schedule_kind = kind;
            if task.schedule_kind == "webhook" {
                task.next_run_at = None;
                task.interval_minutes = None;
                task.run_time = None;
                task.weekdays.clear();
                task.day_of_month = None;
                task.run_at = None;
            }
        }
        if let Some(interval) = patch.interval_minutes {
            task.interval_minutes = Some(interval);
            task.next_run_at = Some(timestamp() + chrono::Duration::minutes(i64::from(interval)));
        }
        if let Some(timezone) = patch.timezone {
            task.timezone = timezone;
        }
        if let Some(run_time) = patch.run_time {
            task.run_time = Some(run_time.format("%H:%M").to_string());
        }
        if let Some(weekdays) = patch.weekdays {
            task.weekdays = weekdays;
        }
        if let Some(day) = patch.day_of_month {
            task.day_of_month = Some(day);
        }
        if let Some(run_at) = patch.run_at {
            task.run_at = Some(run_at);
            task.next_run_at = Some(run_at);
        }
        if let Some(enabled) = patch.enabled {
            task.enabled = enabled;
        }
        task.updated_at = timestamp();
        Ok(task.clone())
    }

    async fn delete_task(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        task_id: Uuid,
    ) -> Result<(), StoreError> {
        self.ensure_deletions_allowed()?;
        let mut tasks = self.tasks.lock().unwrap();
        let before = tasks.len();
        tasks.retain(|task| task.id != task_id);
        if tasks.len() == before {
            return Err(StoreError::not_found("scheduled_task", task_id));
        }
        Ok(())
    }

    async fn list_pulse_digests(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        limit: i64,
    ) -> Result<Vec<PulseDigestView>, StoreError> {
        let mut pulses = self.pulses.lock().unwrap().clone();
        pulses.sort_by_key(|pulse| std::cmp::Reverse(pulse.created_at));
        pulses.truncate(limit.clamp(1, 100) as usize);
        Ok(pulses)
    }

    async fn generate_pulse_digest(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
    ) -> Result<PulseDigestView, StoreError> {
        let digest = PulseDigestView {
            id: Uuid::new_v4(),
            title: "Pulse · 2026-01-01".to_owned(),
            summary: "1 个最近会话 · 1 条记忆 · 1 个待办".to_owned(),
            items: vec![
                PulseItemView {
                    kind: "session".to_owned(),
                    title: "Recent chat".to_owned(),
                    detail: "最近更新".to_owned(),
                    link: Some(format!("session:{}", session_id())),
                },
                PulseItemView {
                    kind: "memory".to_owned(),
                    title: "长期记忆".to_owned(),
                    detail: "Prefer concise answers".to_owned(),
                    link: None,
                },
            ],
            created_at: timestamp(),
            read_at: None,
        };
        self.pulses.lock().unwrap().push(digest.clone());
        Ok(digest)
    }

    async fn mark_pulse_read(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        id: Uuid,
    ) -> Result<PulseDigestView, StoreError> {
        let mut pulses = self.pulses.lock().unwrap();
        let pulse = pulses
            .iter_mut()
            .find(|pulse| pulse.id == id)
            .ok_or_else(|| StoreError::not_found("pulse_digest", id))?;
        pulse.read_at = Some(timestamp());
        Ok(pulse.clone())
    }

    async fn list_notifications(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        limit: i64,
    ) -> Result<Vec<NotificationView>, StoreError> {
        let notifications = self.notifications.lock().unwrap().clone();
        Ok(notifications
            .into_iter()
            .take(limit.clamp(1, 200) as usize)
            .collect())
    }

    async fn get_activity(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        limit: i64,
    ) -> Result<ActivityView, StoreError> {
        let limit = limit.clamp(1, 50) as usize;
        let sessions = self.sessions.lock().unwrap().clone();
        let mut working = Vec::new();
        let mut done = Vec::new();
        for run in self.runs.lock().unwrap().iter() {
            let title = sessions
                .iter()
                .find(|session| session.id == run.session_id)
                .map(|session| session.title.clone())
                .filter(|title| !title.trim().is_empty())
                .unwrap_or_else(|| "会话运行".to_owned());
            let (status, active) = match run.status {
                RunStatus::Queued => ("queued", true),
                RunStatus::Streaming => ("streaming", true),
                RunStatus::ToolCall => ("tool_call", true),
                RunStatus::WaitingApproval => ("waiting_approval", true),
                RunStatus::Completed => ("completed", false),
                RunStatus::Failed => ("failed", false),
                RunStatus::Cancelled => ("cancelled", false),
            };
            let item = ActivityItemView {
                id: run.id.to_string(),
                kind: "run".to_owned(),
                title,
                detail: status.to_owned(),
                status: status.to_owned(),
                session_id: Some(run.session_id),
                run_id: Some(run.id),
                task_id: None,
                link: Some(format!("session:{}", run.session_id)),
                occurred_at: run.created_at,
                due_at: None,
            };
            if active {
                working.push(item);
            } else {
                done.push(item);
            }
        }
        working.truncate(limit);
        done.truncate(limit);

        let watching = self
            .tasks
            .lock()
            .unwrap()
            .iter()
            .filter(|task| task.enabled)
            .take(limit)
            .map(|task| {
                let detail = if task.schedule_kind == "webhook" {
                    format!("{} · 等待触发", task.schedule_kind)
                } else {
                    format!(
                        "{} · 下次 {}",
                        task.schedule_kind,
                        task.next_run_at
                            .map(|value| value.to_rfc3339())
                            .unwrap_or_else(|| "未安排".to_owned())
                    )
                };
                ActivityItemView {
                    id: task.id.to_string(),
                    kind: "task".to_owned(),
                    title: task.name.clone(),
                    detail,
                    status: "watching".to_owned(),
                    session_id: task.session_id,
                    run_id: task.last_run_id,
                    task_id: Some(task.id),
                    link: None,
                    occurred_at: task.created_at,
                    due_at: task.next_run_at,
                }
            })
            .collect();

        let reminders = self
            .notifications
            .lock()
            .unwrap()
            .iter()
            .take(limit)
            .map(|item| ActivityItemView {
                id: item.id.to_string(),
                kind: "notification".to_owned(),
                title: item.title.clone(),
                detail: item.body.clone(),
                status: if item.read_at.is_some() {
                    "read".to_owned()
                } else {
                    "unread".to_owned()
                },
                session_id: None,
                run_id: None,
                task_id: None,
                link: item.link.clone(),
                occurred_at: item.created_at,
                due_at: None,
            })
            .collect();

        Ok(ActivityView {
            working,
            done,
            watching,
            reminders,
        })
    }

    async fn mark_notification_read(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        id: Uuid,
    ) -> Result<NotificationView, StoreError> {
        let mut notifications = self.notifications.lock().unwrap();
        let notification = notifications
            .iter_mut()
            .find(|notification| notification.id == id)
            .ok_or_else(|| StoreError::not_found("notification", id))?;
        notification.read_at = Some(timestamp());
        Ok(notification.clone())
    }

    async fn mark_all_notifications_read(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
    ) -> Result<u64, StoreError> {
        let mut notifications = self.notifications.lock().unwrap();
        let mut changed = 0u64;
        for notification in notifications.iter_mut() {
            if notification.read_at.is_none() {
                notification.read_at = Some(timestamp());
                changed += 1;
            }
        }
        Ok(changed)
    }

    async fn trigger_task(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        task_id: Uuid,
    ) -> Result<ScheduledTaskView, StoreError> {
        let mut tasks = self.tasks.lock().unwrap();
        let task = tasks
            .iter_mut()
            .find(|task| task.id == task_id)
            .ok_or_else(|| StoreError::not_found("scheduled_task", task_id))?;
        task.next_run_at = Some(timestamp());
        task.updated_at = timestamp();
        Ok(task.clone())
    }

    async fn create_task_webhook(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        task_id: Uuid,
        _user_id: UserId,
        token_hash: &str,
    ) -> Result<TaskWebhookView, StoreError> {
        let mut tasks = self.tasks.lock().unwrap();
        let task = tasks
            .iter_mut()
            .find(|task| task.id == task_id)
            .ok_or_else(|| StoreError::not_found("scheduled_task", task_id))?;
        let webhook = MockTaskWebhook {
            token_hash: token_hash.to_owned(),
            created_at: timestamp(),
            last_triggered_at: None,
        };
        task.webhook_configured = true;
        task.webhook_last_triggered_at = None;
        let view = TaskWebhookView {
            task_id,
            configured: true,
            created_at: Some(webhook.created_at),
            last_triggered_at: None,
        };
        self.task_webhooks.lock().unwrap().insert(task_id, webhook);
        Ok(view)
    }

    async fn revoke_task_webhook(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        task_id: Uuid,
        _user_id: UserId,
    ) -> Result<TaskWebhookView, StoreError> {
        let mut tasks = self.tasks.lock().unwrap();
        let task = tasks
            .iter_mut()
            .find(|task| task.id == task_id)
            .ok_or_else(|| StoreError::not_found("scheduled_task", task_id))?;
        task.webhook_configured = false;
        let removed = self.task_webhooks.lock().unwrap().remove(&task_id);
        Ok(TaskWebhookView {
            task_id,
            configured: false,
            created_at: None,
            last_triggered_at: removed.and_then(|webhook| webhook.last_triggered_at),
        })
    }

    async fn trigger_task_webhook(
        &self,
        token_hash: &str,
        _payload: &serde_json::Value,
    ) -> Result<bool, StoreError> {
        let task_id = {
            let webhooks = self.task_webhooks.lock().unwrap();
            webhooks
                .iter()
                .find(|(_, webhook)| webhook.token_hash == token_hash)
                .map(|(task_id, _)| *task_id)
        };
        let Some(task_id) = task_id else {
            return Ok(false);
        };
        let task = {
            let tasks = self.tasks.lock().unwrap();
            tasks.iter().find(|task| task.id == task_id).cloned()
        };
        let Some(task) = task else {
            return Ok(false);
        };
        if !task.enabled {
            return Ok(false);
        }
        let session_id = match task.session_id {
            Some(session_id)
                if self.sessions.lock().unwrap().iter().any(|session| {
                    session.id == session_id && !session.archived && !session.temporary
                }) =>
            {
                session_id
            }
            _ => {
                let session = SessionView {
                    id: SessionId::new(Uuid::new_v4()),
                    title: task.name.clone(),
                    pinned: false,
                    archived: false,
                    temporary: false,
                    group_chat: false,
                    project_id: task.project_id,
                    created_at: timestamp(),
                    updated_at: timestamp(),
                };
                let id = session.id;
                self.sessions.lock().unwrap().push(session);
                id
            }
        };
        let run_id = RunId::new(Uuid::new_v4());
        self.runs.lock().unwrap().push(RunView {
            id: run_id,
            session_id,
            status: RunStatus::Queued,
            created_at: timestamp(),
        });
        if let Some(task) = self
            .tasks
            .lock()
            .unwrap()
            .iter_mut()
            .find(|task| task.id == task_id)
        {
            task.last_run_at = Some(timestamp());
            task.last_run_id = Some(run_id);
            task.updated_at = timestamp();
        }
        let triggered_at =
            if let Some(webhook) = self.task_webhooks.lock().unwrap().get_mut(&task_id) {
                webhook.last_triggered_at = Some(timestamp());
                webhook.last_triggered_at
            } else {
                None
            };
        if let Some(task) = self
            .tasks
            .lock()
            .unwrap()
            .iter_mut()
            .find(|task| task.id == task_id)
        {
            task.webhook_last_triggered_at = triggered_at;
        }
        let link = format!("session:{session_id}");
        self.notifications.lock().unwrap().push(NotificationView {
            id: Uuid::new_v4(),
            kind: "task".to_owned(),
            title: "Webhook 任务已运行".to_owned(),
            body: task.name,
            link: Some(link),
            read_at: None,
            created_at: timestamp(),
        });
        Ok(true)
    }

    async fn create_task_share(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        task_id: Uuid,
        token_hash: &str,
        expires_at: Option<DateTime<Utc>>,
    ) -> Result<TaskShareView, StoreError> {
        if !self
            .tasks
            .lock()
            .unwrap()
            .iter()
            .any(|task| task.id == task_id)
        {
            return Err(StoreError::not_found("scheduled_task", task_id));
        }
        let view = TaskShareView {
            id: Uuid::new_v4(),
            task_id,
            expires_at,
            revoked_at: None,
            created_at: timestamp(),
        };
        self.task_shares.lock().unwrap().push(MockTaskShare {
            view: view.clone(),
            token_hash: token_hash.to_owned(),
            task_id,
        });
        Ok(view)
    }

    async fn list_task_shares(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        task_id: Uuid,
    ) -> Result<Vec<TaskShareView>, StoreError> {
        if !self
            .tasks
            .lock()
            .unwrap()
            .iter()
            .any(|task| task.id == task_id)
        {
            return Err(StoreError::not_found("scheduled_task", task_id));
        }
        Ok(self
            .task_shares
            .lock()
            .unwrap()
            .iter()
            .filter(|share| share.task_id == task_id)
            .map(|share| share.view.clone())
            .collect())
    }

    async fn revoke_task_share(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        share_id: Uuid,
    ) -> Result<TaskShareView, StoreError> {
        let mut shares = self.task_shares.lock().unwrap();
        let share = shares
            .iter_mut()
            .find(|share| share.view.id == share_id)
            .ok_or_else(|| StoreError::not_found("task_share", share_id))?;
        share.view.revoked_at = Some(timestamp());
        Ok(share.view.clone())
    }

    async fn public_task_share(
        &self,
        token_hash: &str,
    ) -> Result<Option<PublicTaskShareView>, StoreError> {
        let Some(share) = self
            .task_shares
            .lock()
            .unwrap()
            .iter()
            .find(|share| {
                share.token_hash == token_hash
                    && share.view.revoked_at.is_none()
                    && share
                        .view
                        .expires_at
                        .is_none_or(|expires_at| expires_at > Utc::now())
            })
            .cloned()
        else {
            return Ok(None);
        };
        let task = self
            .tasks
            .lock()
            .unwrap()
            .iter()
            .find(|task| task.id == share.task_id)
            .cloned();
        let Some(task) = task else {
            return Ok(None);
        };
        Ok(Some(PublicTaskShareView {
            id: share.view.id,
            name: task.name,
            prompt: task.prompt,
            model: task.model,
            schedule_kind: task.schedule_kind,
            interval_minutes: task.interval_minutes,
            timezone: task.timezone,
            run_time: task.run_time,
            weekdays: task.weekdays,
            day_of_month: task.day_of_month,
            run_at: task.run_at,
            expires_at: share.view.expires_at,
            created_at: share.view.created_at,
        }))
    }

    async fn import_task_share(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        token_hash: &str,
    ) -> Result<ScheduledTaskView, StoreError> {
        let share = self
            .task_shares
            .lock()
            .unwrap()
            .iter()
            .find(|share| {
                share.token_hash == token_hash
                    && share.view.revoked_at.is_none()
                    && share
                        .view
                        .expires_at
                        .is_none_or(|expires_at| expires_at > Utc::now())
            })
            .cloned()
            .ok_or_else(|| StoreError::not_found("task_share", "token"))?;
        let source = self
            .tasks
            .lock()
            .unwrap()
            .iter()
            .find(|task| task.id == share.task_id)
            .cloned()
            .ok_or_else(|| StoreError::not_found("task_share", share.view.id))?;
        let imported = ScheduledTaskView {
            id: Uuid::new_v4(),
            name: source.name,
            prompt: source.prompt,
            model: source.model,
            project_id: None,
            session_id: None,
            agent_id: None,
            interval_minutes: source.interval_minutes,
            schedule_kind: source.schedule_kind.clone(),
            source_kind: "task".to_owned(),
            timezone: source.timezone,
            run_time: source.run_time,
            weekdays: source.weekdays,
            day_of_month: source.day_of_month,
            run_at: source.run_at,
            enabled: source.enabled,
            last_run_at: None,
            next_run_at: if source.schedule_kind == "webhook" {
                None
            } else {
                source.next_run_at
            },
            last_run_id: None,
            webhook_configured: false,
            webhook_last_triggered_at: None,
            created_at: timestamp(),
            updated_at: timestamp(),
        };
        self.tasks.lock().unwrap().push(imported.clone());
        Ok(imported)
    }

    async fn list_artifacts(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        session_id: SessionId,
    ) -> Result<Vec<ArtifactView>, StoreError> {
        Ok(self
            .artifacts
            .lock()
            .unwrap()
            .iter()
            .filter(|artifact| artifact.session_id == session_id)
            .cloned()
            .collect())
    }

    async fn list_space_artifacts(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        limit: i64,
    ) -> Result<Vec<ArtifactView>, StoreError> {
        Ok(self
            .artifacts
            .lock()
            .unwrap()
            .iter()
            .take(limit.clamp(1, 200) as usize)
            .cloned()
            .collect())
    }

    async fn get_artifact(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        artifact_id: Uuid,
    ) -> Result<ArtifactView, StoreError> {
        self.artifacts
            .lock()
            .unwrap()
            .iter()
            .find(|artifact| artifact.id == artifact_id)
            .cloned()
            .ok_or_else(|| StoreError::not_found("artifact", artifact_id))
    }

    async fn artifact_can_write(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        artifact_id: Uuid,
    ) -> Result<bool, StoreError> {
        let artifact = self
            .get_artifact(tenant_id(), space_id(), artifact_id)
            .await?;
        let Some(actor) = crate::state::current_actor() else {
            return Ok(true);
        };
        if actor.role == Role::Viewer {
            return Ok(false);
        }
        let session = self
            .sessions
            .lock()
            .unwrap()
            .iter()
            .find(|session| session.id == artifact.session_id)
            .cloned()
            .ok_or_else(|| StoreError::not_found("session", artifact.session_id))?;
        Ok(match session.project_id {
            Some(project_id) => self
                .project_role(project_id)
                .is_some_and(|(_, role)| role != "viewer"),
            None => true,
        })
    }

    async fn create_artifact(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        session_id: SessionId,
        _user_id: UserId,
        input: NewArtifactInput,
    ) -> Result<ArtifactView, StoreError> {
        let view = ArtifactView {
            id: Uuid::new_v4(),
            session_id,
            run_id: None,
            message_id: input.message_id,
            title: input.title,
            kind: input.kind,
            language: input.language,
            content: input.content,
            version: 1,
            created_at: timestamp(),
            updated_at: timestamp(),
        };
        self.artifacts.lock().unwrap().push(view.clone());
        self.record_artifact_version(&view, Some(_user_id));
        Ok(view)
    }

    async fn update_artifact(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        artifact_id: Uuid,
        patch: ArtifactPatch,
    ) -> Result<ArtifactView, StoreError> {
        let mut artifacts = self.artifacts.lock().unwrap();
        let artifact = artifacts
            .iter_mut()
            .find(|artifact| artifact.id == artifact_id)
            .ok_or_else(|| StoreError::not_found("artifact", artifact_id))?;
        if let Some(title) = patch.title {
            artifact.title = title;
        }
        if let Some(language) = patch.language {
            artifact.language = language;
        }
        if let Some(content) = patch.content {
            artifact.content = content;
        }
        artifact.version += 1;
        artifact.updated_at = timestamp();
        let view = artifact.clone();
        drop(artifacts);
        self.record_artifact_version(&view, patch.user_id);
        Ok(view)
    }

    async fn list_artifact_versions(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        artifact_id: Uuid,
    ) -> Result<Vec<ArtifactVersionView>, StoreError> {
        if !self
            .artifacts
            .lock()
            .unwrap()
            .iter()
            .any(|artifact| artifact.id == artifact_id)
        {
            return Err(StoreError::not_found("artifact", artifact_id));
        }
        let mut rows: Vec<ArtifactVersionView> = self
            .artifact_versions
            .lock()
            .unwrap()
            .iter()
            .filter(|(id, _)| *id == artifact_id)
            .map(|(_, version)| version.clone())
            .collect();
        rows.sort_by_key(|row| std::cmp::Reverse(row.version));
        Ok(rows)
    }

    async fn restore_artifact_version(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        user_id: UserId,
        artifact_id: Uuid,
        version: i32,
    ) -> Result<ArtifactView, StoreError> {
        let target = self
            .artifact_versions
            .lock()
            .unwrap()
            .iter()
            .find(|(id, item)| *id == artifact_id && item.version == version)
            .map(|(_, item)| item.clone())
            .ok_or_else(|| StoreError::not_found("artifact_version", version))?;
        let mut artifacts = self.artifacts.lock().unwrap();
        let artifact = artifacts
            .iter_mut()
            .find(|artifact| artifact.id == artifact_id)
            .ok_or_else(|| StoreError::not_found("artifact", artifact_id))?;
        artifact.title = target.title;
        artifact.language = target.language;
        artifact.content = target.content;
        artifact.version += 1;
        artifact.updated_at = timestamp();
        let view = artifact.clone();
        drop(artifacts);
        self.record_artifact_version(&view, Some(user_id));
        Ok(view)
    }

    async fn create_artifact_share(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        artifact_id: Uuid,
        token_hash: &str,
        expires_at: Option<DateTime<Utc>>,
    ) -> Result<ArtifactShareView, StoreError> {
        if !self
            .artifacts
            .lock()
            .unwrap()
            .iter()
            .any(|artifact| artifact.id == artifact_id)
        {
            return Err(StoreError::not_found("artifact", artifact_id));
        }
        let view = ArtifactShareView {
            id: Uuid::new_v4(),
            artifact_id,
            expires_at,
            revoked_at: None,
            created_at: timestamp(),
        };
        self.artifact_shares
            .lock()
            .unwrap()
            .push((view.clone(), token_hash.to_owned()));
        Ok(view)
    }

    async fn create_artifact_export(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        input: ArtifactExportInput<'_>,
    ) -> Result<ArtifactView, StoreError> {
        let artifact = self
            .artifacts
            .lock()
            .unwrap()
            .iter()
            .find(|artifact| artifact.id == input.artifact_id)
            .cloned()
            .ok_or_else(|| StoreError::not_found("artifact", input.artifact_id))?;
        self.artifact_exports.lock().unwrap().insert(
            input.token_hash.to_owned(),
            (artifact.clone(), input.format.to_owned(), input.expires_at),
        );
        Ok(artifact)
    }

    async fn public_artifact_export(
        &self,
        token_hash: &str,
    ) -> Result<Option<ArtifactExportDownloadView>, StoreError> {
        let stored = self
            .artifact_exports
            .lock()
            .unwrap()
            .get(token_hash)
            .cloned();
        let Some((artifact, format, expires_at)) = stored else {
            return Ok(None);
        };
        if expires_at <= Utc::now()
            || !self
                .artifacts
                .lock()
                .unwrap()
                .iter()
                .any(|item| item.id == artifact.id)
        {
            return Ok(None);
        }
        Ok(Some(ArtifactExportDownloadView { artifact, format }))
    }

    async fn list_artifact_shares(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        artifact_id: Uuid,
    ) -> Result<Vec<ArtifactShareView>, StoreError> {
        if !self
            .artifacts
            .lock()
            .unwrap()
            .iter()
            .any(|artifact| artifact.id == artifact_id)
        {
            return Err(StoreError::not_found("artifact", artifact_id));
        }
        Ok(self
            .artifact_shares
            .lock()
            .unwrap()
            .iter()
            .filter(|(share, _)| share.artifact_id == artifact_id)
            .map(|(share, _)| share.clone())
            .collect())
    }

    async fn revoke_artifact_share(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        share_id: Uuid,
    ) -> Result<ArtifactShareView, StoreError> {
        let mut shares = self.artifact_shares.lock().unwrap();
        let (share, _) = shares
            .iter_mut()
            .find(|(share, _)| share.id == share_id)
            .ok_or_else(|| StoreError::not_found("artifact_share", share_id))?;
        share.revoked_at = Some(timestamp());
        Ok(share.clone())
    }

    async fn public_artifact_share(
        &self,
        token_hash: &str,
    ) -> Result<Option<PublicArtifactShareView>, StoreError> {
        let Some((share, _)) = self
            .artifact_shares
            .lock()
            .unwrap()
            .iter()
            .find(|(share, hash)| {
                hash == token_hash
                    && share.revoked_at.is_none()
                    && share.expires_at.is_none_or(|expiry| expiry > Utc::now())
            })
            .cloned()
        else {
            return Ok(None);
        };
        let Some(artifact) = self
            .artifacts
            .lock()
            .unwrap()
            .iter()
            .find(|artifact| artifact.id == share.artifact_id)
            .cloned()
        else {
            return Ok(None);
        };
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
        _tenant_id: TenantId,
        _space_id: SpaceId,
        user_id: UserId,
        token_hash: &str,
    ) -> Result<ImportedArtifactShareView, StoreError> {
        let profile = self
            .public_artifact_share(token_hash)
            .await?
            .ok_or_else(|| StoreError::not_found("artifact_share", "token"))?;
        let session = SessionView {
            id: SessionId::new(Uuid::new_v4()),
            title: profile.title.clone(),
            pinned: false,
            archived: false,
            temporary: false,
            group_chat: false,
            project_id: None,
            created_at: timestamp(),
            updated_at: timestamp(),
        };
        self.sessions.lock().unwrap().push(session.clone());
        let artifact = ArtifactView {
            id: Uuid::new_v4(),
            session_id: session.id,
            run_id: None,
            message_id: None,
            title: profile.title,
            kind: profile.kind,
            language: profile.language,
            content: profile.content,
            version: 1,
            created_at: timestamp(),
            updated_at: timestamp(),
        };
        self.artifacts.lock().unwrap().push(artifact.clone());
        self.record_artifact_version(&artifact, Some(user_id));
        Ok(ImportedArtifactShareView { session, artifact })
    }

    async fn get_artifact_site(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        artifact_id: Uuid,
    ) -> Result<Option<SiteView>, StoreError> {
        Ok(self
            .sites
            .lock()
            .unwrap()
            .iter()
            .find(|site| site.view.artifact_id == artifact_id)
            .map(|site| site.view.clone()))
    }

    async fn publish_site(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        user_id: UserId,
        input: PublishSiteInput<'_>,
    ) -> Result<SiteView, StoreError> {
        let PublishSiteInput {
            artifact_id,
            slug,
            title,
            description,
        } = input;
        let artifact = self
            .artifacts
            .lock()
            .unwrap()
            .iter()
            .find(|artifact| artifact.id == artifact_id)
            .cloned()
            .ok_or_else(|| StoreError::not_found("artifact", artifact_id))?;
        let mut sites = self.sites.lock().unwrap();
        let title = title.map(str::trim).filter(|value| !value.is_empty());
        let description = description.map(str::trim);
        if let Some(site) = sites
            .iter_mut()
            .find(|site| site.view.artifact_id == artifact_id)
        {
            if let Some(title) = title {
                site.view.title = title.to_owned();
            }
            if let Some(description) = description {
                site.view.description = description.to_owned();
            }
            site.view.kind = artifact.kind;
            site.view.language = artifact.language;
            site.view.artifact_version = artifact.version;
            site.view.published_at = timestamp();
            site.view.updated_at = timestamp();
            site.content = artifact.content;
            return Ok(site.view.clone());
        }
        let view = SiteView {
            id: Uuid::new_v4(),
            artifact_id,
            slug: slug.to_owned(),
            title: title.unwrap_or(&artifact.title).to_owned(),
            description: description.unwrap_or("").to_owned(),
            kind: artifact.kind,
            language: artifact.language,
            artifact_version: artifact.version,
            path: format!("/sites/{slug}"),
            published_at: timestamp(),
            created_at: timestamp(),
            updated_at: timestamp(),
        };
        sites.push(MockSite {
            view: view.clone(),
            content: artifact.content,
            owner_id: Some(user_id),
        });
        Ok(view)
    }

    async fn unpublish_site(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        artifact_id: Uuid,
    ) -> Result<(), StoreError> {
        let mut sites = self.sites.lock().unwrap();
        let before = sites.len();
        sites.retain(|site| site.view.artifact_id != artifact_id);
        if sites.len() == before {
            return Err(StoreError::not_found("site", artifact_id));
        }
        Ok(())
    }

    async fn list_sites(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
    ) -> Result<Vec<SiteView>, StoreError> {
        Ok(self
            .sites
            .lock()
            .unwrap()
            .iter()
            .map(|site| site.view.clone())
            .collect())
    }

    async fn public_site(&self, slug: &str) -> Result<Option<PublicSiteView>, StoreError> {
        let site = self
            .sites
            .lock()
            .unwrap()
            .iter()
            .find(|site| site.view.slug == slug)
            .cloned();
        Ok(site.map(|site| PublicSiteView {
            id: site.view.id,
            slug: site.view.slug,
            title: site.view.title,
            description: site.view.description,
            kind: site.view.kind,
            language: site.view.language,
            artifact_version: site.view.artifact_version,
            content: site.content,
            published_at: site.view.published_at,
            updated_at: site.view.updated_at,
        }))
    }

    async fn remix_site(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        user_id: UserId,
        slug: &str,
    ) -> Result<ImportedArtifactShareView, StoreError> {
        let site = self
            .sites
            .lock()
            .unwrap()
            .iter()
            .find(|site| site.view.slug == slug)
            .cloned()
            .ok_or_else(|| StoreError::not_found("site", slug))?;
        let session = SessionView {
            id: SessionId::new(Uuid::new_v4()),
            title: site.view.title.clone(),
            pinned: false,
            archived: false,
            temporary: false,
            group_chat: false,
            project_id: None,
            created_at: timestamp(),
            updated_at: timestamp(),
        };
        self.sessions.lock().unwrap().push(session.clone());
        let artifact = ArtifactView {
            id: Uuid::new_v4(),
            session_id: session.id,
            run_id: None,
            message_id: None,
            title: site.view.title,
            kind: site.view.kind,
            language: site.view.language,
            content: site.content,
            version: 1,
            created_at: timestamp(),
            updated_at: timestamp(),
        };
        self.artifacts.lock().unwrap().push(artifact.clone());
        self.record_artifact_version(&artifact, Some(user_id));
        Ok(ImportedArtifactShareView { session, artifact })
    }

    async fn apply_artifact_edit(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        artifact_id: Uuid,
        user_id: UserId,
        edit: ArtifactCollabEdit,
    ) -> Result<ArtifactCollabResult, StoreError> {
        let mut artifacts = self.artifacts.lock().unwrap();
        let artifact = artifacts
            .iter_mut()
            .find(|artifact| artifact.id == artifact_id)
            .ok_or_else(|| StoreError::not_found("artifact", artifact_id))?;
        let exact = edit.base_version == artifact.version;
        let base = if exact {
            None
        } else {
            self.artifact_versions
                .lock()
                .unwrap()
                .iter()
                .find(|(id, version)| *id == artifact_id && version.version == edit.base_version)
                .map(|(_, version)| version.clone())
        };
        let merge =
            |base: Option<&str>, current: &str, incoming: Option<String>| -> (String, usize) {
                let Some(incoming) = incoming else {
                    return (current.to_owned(), 0);
                };
                if incoming == current {
                    return (current.to_owned(), 0);
                }
                if exact {
                    return (incoming, 0);
                }
                let Some(base) = base else {
                    return (incoming, 0);
                };
                if incoming == base {
                    return (current.to_owned(), 0);
                }
                if current == base {
                    return (incoming, 0);
                }
                let merged = lanting_store::merge::merge_text(base, current, &incoming);
                (merged.text, merged.overlapping)
            };
        let (title, title_overlap) = merge(
            base.as_ref().map(|version| version.title.as_str()),
            &artifact.title,
            edit.title,
        );
        let (language, language_overlap) = merge(
            base.as_ref().map(|version| version.language.as_str()),
            &artifact.language,
            edit.language,
        );
        let (content, content_overlap) = merge(
            base.as_ref().map(|version| version.content.as_str()),
            &artifact.content,
            edit.content,
        );
        let overlapping = title_overlap + language_overlap + content_overlap;
        if title != artifact.title || language != artifact.language || content != artifact.content {
            artifact.title = title;
            artifact.language = language;
            artifact.content = content;
            artifact.version += 1;
            artifact.updated_at = timestamp();
            let view = artifact.clone();
            drop(artifacts);
            self.record_artifact_version(&view, Some(user_id));
            return Ok(ArtifactCollabResult {
                artifact: view,
                overlapping,
            });
        }
        Ok(ArtifactCollabResult {
            artifact: artifact.clone(),
            overlapping,
        })
    }

    async fn delete_artifact(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        artifact_id: Uuid,
    ) -> Result<(), StoreError> {
        self.ensure_deletions_allowed()?;
        let mut artifacts = self.artifacts.lock().unwrap();
        let before = artifacts.len();
        artifacts.retain(|artifact| artifact.id != artifact_id);
        if artifacts.len() == before {
            return Err(StoreError::not_found("artifact", artifact_id));
        }
        drop(artifacts);
        self.artifact_shares
            .lock()
            .unwrap()
            .retain(|(share, _)| share.artifact_id != artifact_id);
        self.artifact_versions
            .lock()
            .unwrap()
            .retain(|(id, _)| *id != artifact_id);
        Ok(())
    }

    async fn list_artifact_comments(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        artifact_id: Uuid,
    ) -> Result<Vec<ArtifactCommentView>, StoreError> {
        Ok(self
            .artifact_comments
            .lock()
            .unwrap()
            .iter()
            .filter(|comment| comment.artifact_id == artifact_id)
            .cloned()
            .collect())
    }

    async fn create_artifact_comment(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        artifact_id: Uuid,
        user_id: UserId,
        body: &str,
    ) -> Result<ArtifactCommentView, StoreError> {
        if !self
            .artifacts
            .lock()
            .unwrap()
            .iter()
            .any(|artifact| artifact.id == artifact_id)
        {
            return Err(StoreError::not_found("artifact", artifact_id));
        }
        let author_name = self
            .display_name
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| "Member".to_owned());
        let comment = ArtifactCommentView {
            id: Uuid::new_v4(),
            artifact_id,
            user_id,
            author_name,
            body: body.to_owned(),
            resolved: false,
            resolved_by_user_id: None,
            resolved_at: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        self.artifact_comments.lock().unwrap().push(comment.clone());
        Ok(comment)
    }

    async fn resolve_artifact_comment(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        artifact_id: Uuid,
        comment_id: Uuid,
        resolved: bool,
        user_id: UserId,
    ) -> Result<ArtifactCommentView, StoreError> {
        let mut comments = self.artifact_comments.lock().unwrap();
        let comment = comments
            .iter_mut()
            .find(|comment| comment.artifact_id == artifact_id && comment.id == comment_id)
            .ok_or_else(|| StoreError::not_found("artifact_comment", comment_id))?;
        comment.resolved = resolved;
        comment.resolved_by_user_id = resolved.then_some(user_id);
        comment.resolved_at = resolved.then(Utc::now);
        comment.updated_at = Utc::now();
        Ok(comment.clone())
    }

    async fn delete_artifact_comment(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        artifact_id: Uuid,
        comment_id: Uuid,
    ) -> Result<(), StoreError> {
        let mut comments = self.artifact_comments.lock().unwrap();
        let before = comments.len();
        comments
            .retain(|comment| !(comment.artifact_id == artifact_id && comment.id == comment_id));
        if comments.len() == before {
            return Err(StoreError::not_found("artifact_comment", comment_id));
        }
        Ok(())
    }

    async fn synthesize_speech(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _session_id: Option<SessionId>,
        input: SpeechInput,
    ) -> Result<SpeechClip, SpeechError> {
        Ok(SpeechClip {
            url: "/media/audio-token".to_owned(),
            mime: "audio/mpeg".to_owned(),
            model: input.model,
            voice: input.voice,
        })
    }

    async fn transcribe_audio(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        input: AudioTranscriptionInput,
    ) -> Result<String, SpeechError> {
        Ok(format!("transcript of {}", input.filename))
    }

    async fn list_generated_media(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        session_id: Option<SessionId>,
        limit: i64,
    ) -> Result<Vec<MediaItemView>, StoreError> {
        let rows = self.media_items.lock().unwrap().clone();
        Ok(rows
            .into_iter()
            .filter(|item| session_id.is_none_or(|id| item.session_id == Some(id)))
            .take(limit.max(0) as usize)
            .collect())
    }

    async fn list_prompts(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
    ) -> Result<Vec<PromptView>, StoreError> {
        Ok(self.prompts.lock().unwrap().clone())
    }

    async fn create_prompt(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        title: &str,
        body: &str,
    ) -> Result<PromptView, StoreError> {
        let view = PromptView {
            id: Uuid::new_v4(),
            title: title.to_owned(),
            body: body.to_owned(),
            created_at: timestamp(),
            updated_at: timestamp(),
        };
        self.prompts.lock().unwrap().push(view.clone());
        Ok(view)
    }

    async fn update_prompt(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        prompt_id: Uuid,
        title: Option<&str>,
        body: Option<&str>,
    ) -> Result<PromptView, StoreError> {
        let mut prompts = self.prompts.lock().unwrap();
        let prompt = prompts
            .iter_mut()
            .find(|prompt| prompt.id == prompt_id)
            .ok_or_else(|| StoreError::not_found("prompt", prompt_id))?;
        if let Some(title) = title {
            prompt.title = title.to_owned();
        }
        if let Some(body) = body {
            prompt.body = body.to_owned();
        }
        prompt.updated_at = timestamp();
        Ok(prompt.clone())
    }

    async fn delete_prompt(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        prompt_id: Uuid,
    ) -> Result<(), StoreError> {
        self.ensure_deletions_allowed()?;
        let mut prompts = self.prompts.lock().unwrap();
        let before = prompts.len();
        prompts.retain(|prompt| prompt.id != prompt_id);
        if prompts.len() == before {
            return Err(StoreError::not_found("prompt", prompt_id));
        }
        Ok(())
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

    async fn run_tree(
        &self,
        _tenant_id: TenantId,
        run_id: RunId,
    ) -> Result<Vec<RunTreeNodeView>, StoreError> {
        let run = self
            .runs
            .lock()
            .unwrap()
            .iter()
            .find(|run| run.id == run_id)
            .cloned()
            .ok_or_else(|| StoreError::not_found("run", run_id))?;
        Ok(vec![RunTreeNodeView {
            id: run.id,
            parent_run_id: None,
            session_id: run.session_id,
            status: run.status,
            model: "mock-model".to_owned(),
            budget: json!({}),
            error: None,
            created_at: run.created_at,
            finished_at: None,
        }])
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

    async fn list_projects(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
    ) -> Result<Vec<ProjectView>, StoreError> {
        let projects = self.projects.lock().unwrap().clone();
        Ok(projects
            .into_iter()
            .filter_map(|mut project| {
                let role = match crate::state::current_actor() {
                    Some(actor) => self.project_role_for(&project, actor)?,
                    None => "owner".to_owned(),
                };
                project.role = role;
                Some(project)
            })
            .collect())
    }

    async fn create_project(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        new: NewProjectInput,
    ) -> Result<ProjectView, StoreError> {
        let actor = crate::state::current_actor();
        let view = ProjectView {
            id: project_id(),
            name: new.name,
            instructions: new.instructions,
            default_model: new.default_model,
            repository_url: new.repository_url,
            visibility: new.visibility,
            created_by_user_id: actor.map(|principal| principal.user_id),
            role: "owner".to_owned(),
            created_at: timestamp(),
        };
        self.projects.lock().unwrap().push(view.clone());
        Ok(view)
    }

    async fn update_project(
        &self,
        _tenant_id: TenantId,
        project_id: ProjectId,
        patch: ProjectPatch,
    ) -> Result<ProjectView, StoreError> {
        let role = self
            .project_role(project_id)
            .map(|(_, role)| role)
            .ok_or_else(|| StoreError::not_found("project", project_id))?;
        if role == "viewer" {
            return Err(StoreError::not_found("project", project_id));
        }
        if patch.visibility.is_some() && role != "owner" {
            return Err(StoreError::Conflict(
                "only the project owner can change visibility".to_owned(),
            ));
        }
        let mut projects = self.projects.lock().unwrap();
        let project = projects
            .iter_mut()
            .find(|project| project.id == project_id)
            .ok_or_else(|| StoreError::not_found("project", project_id))?;
        if let Some(name) = patch.name {
            project.name = name;
        }
        if let Some(instructions) = patch.instructions {
            project.instructions = instructions;
        }
        if let Some(default_model) = patch.default_model {
            project.default_model = default_model;
        }
        if let Some(visibility) = patch.visibility {
            project.visibility = visibility;
        }
        project.role = role;
        Ok(project.clone())
    }

    async fn delete_project(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        project_id: ProjectId,
    ) -> Result<(), StoreError> {
        self.ensure_deletions_allowed()?;
        let (_, role) = self
            .project_role(project_id)
            .ok_or_else(|| StoreError::not_found("project", project_id))?;
        if role != "owner" {
            return Err(StoreError::not_found("project", project_id));
        }
        let mut projects = self.projects.lock().unwrap();
        let before = projects.len();
        projects.retain(|project| project.id != project_id);
        if projects.len() == before {
            return Err(StoreError::not_found("project", project_id));
        }
        drop(projects);
        self.project_shares
            .lock()
            .unwrap()
            .retain(|(share, _)| share.project_id != project_id);
        self.project_members
            .lock()
            .unwrap()
            .retain(|(id, _)| *id != project_id);
        Ok(())
    }

    async fn list_project_members(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        project_id: ProjectId,
    ) -> Result<Vec<ProjectMemberView>, StoreError> {
        let (project, _) = self
            .project_role(project_id)
            .ok_or_else(|| StoreError::not_found("project", project_id))?;
        let mut rows = Vec::new();
        if let Some(owner_id) = project.created_by_user_id
            && let Some(member) = self
                .members
                .lock()
                .unwrap()
                .iter()
                .find(|member| member.user_id == owner_id)
        {
            rows.push(ProjectMemberView {
                user_id: member.user_id,
                email: member.email.clone(),
                display_name: member.display_name.clone(),
                role: "owner".to_owned(),
                created_at: project.created_at,
            });
        }
        rows.extend(
            self.project_members
                .lock()
                .unwrap()
                .iter()
                .filter(|(id, _)| *id == project_id)
                .map(|(_, member)| member.clone()),
        );
        Ok(rows)
    }

    async fn set_project_member(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        project_id: ProjectId,
        user_id: UserId,
        role: &str,
    ) -> Result<ProjectMemberView, StoreError> {
        let (project, caller_role) = self
            .project_role(project_id)
            .ok_or_else(|| StoreError::not_found("project", project_id))?;
        if caller_role != "owner" {
            return Err(StoreError::Conflict(
                "only the project owner can manage collaborators".to_owned(),
            ));
        }
        if project.created_by_user_id == Some(user_id) {
            return Err(StoreError::Conflict(
                "the project owner already has full access".to_owned(),
            ));
        }
        let member = self
            .members
            .lock()
            .unwrap()
            .iter()
            .find(|member| member.user_id == user_id)
            .cloned()
            .ok_or_else(|| StoreError::not_found("member", user_id))?;
        let view = ProjectMemberView {
            user_id,
            email: member.email,
            display_name: member.display_name,
            role: role.to_owned(),
            created_at: timestamp(),
        };
        let mut rows = self.project_members.lock().unwrap();
        if let Some((_, existing)) = rows
            .iter_mut()
            .find(|(id, member)| *id == project_id && member.user_id == user_id)
        {
            *existing = view.clone();
        } else {
            rows.push((project_id, view.clone()));
        }
        Ok(view)
    }

    async fn remove_project_member(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        project_id: ProjectId,
        user_id: UserId,
    ) -> Result<(), StoreError> {
        let (_, caller_role) = self
            .project_role(project_id)
            .ok_or_else(|| StoreError::not_found("project", project_id))?;
        if caller_role != "owner" {
            return Err(StoreError::Conflict(
                "only the project owner can manage collaborators".to_owned(),
            ));
        }
        let mut rows = self.project_members.lock().unwrap();
        let before = rows.len();
        rows.retain(|(id, member)| !(*id == project_id && member.user_id == user_id));
        if rows.len() == before {
            return Err(StoreError::not_found("project_member", user_id));
        }
        Ok(())
    }

    async fn create_project_share(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        project_id: ProjectId,
        token_hash: &str,
        expires_at: Option<DateTime<Utc>>,
    ) -> Result<ProjectShareView, StoreError> {
        if !self
            .projects
            .lock()
            .unwrap()
            .iter()
            .any(|project| project.id == project_id)
        {
            return Err(StoreError::not_found("project", project_id));
        }
        let view = ProjectShareView {
            id: Uuid::new_v4(),
            project_id,
            expires_at,
            revoked_at: None,
            created_at: timestamp(),
        };
        self.project_shares
            .lock()
            .unwrap()
            .push((view.clone(), token_hash.to_owned()));
        Ok(view)
    }

    async fn list_project_shares(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        project_id: ProjectId,
    ) -> Result<Vec<ProjectShareView>, StoreError> {
        if !self
            .projects
            .lock()
            .unwrap()
            .iter()
            .any(|project| project.id == project_id)
        {
            return Err(StoreError::not_found("project", project_id));
        }
        Ok(self
            .project_shares
            .lock()
            .unwrap()
            .iter()
            .filter(|(share, _)| share.project_id == project_id)
            .map(|(share, _)| share.clone())
            .collect())
    }

    async fn revoke_project_share(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        share_id: Uuid,
    ) -> Result<ProjectShareView, StoreError> {
        let mut shares = self.project_shares.lock().unwrap();
        let (share, _) = shares
            .iter_mut()
            .find(|(share, _)| share.id == share_id)
            .ok_or_else(|| StoreError::not_found("project_share", share_id))?;
        share.revoked_at = Some(timestamp());
        Ok(share.clone())
    }

    async fn public_project_share(
        &self,
        token_hash: &str,
    ) -> Result<Option<PublicProjectShareView>, StoreError> {
        let Some((share, _)) = self
            .project_shares
            .lock()
            .unwrap()
            .iter()
            .find(|(share, hash)| {
                hash == token_hash
                    && share.revoked_at.is_none()
                    && share.expires_at.is_none_or(|expiry| expiry > Utc::now())
            })
            .cloned()
        else {
            return Ok(None);
        };
        let Some(project) = self
            .projects
            .lock()
            .unwrap()
            .iter()
            .find(|project| project.id == share.project_id)
            .cloned()
        else {
            return Ok(None);
        };
        let session_titles = self
            .sessions
            .lock()
            .unwrap()
            .iter()
            .filter(|session| session.project_id == Some(project.id) && !session.temporary)
            .map(|session| session.title.clone())
            .collect();
        let collection_ids = self
            .collections
            .lock()
            .unwrap()
            .iter()
            .filter(|collection| collection.project_id == Some(project.id))
            .map(|collection| collection.id)
            .collect::<HashSet<_>>();
        let mut file_names = Vec::new();
        for document in self.documents.lock().unwrap().iter() {
            if document
                .collection_id
                .is_some_and(|id| collection_ids.contains(&id))
                && !file_names.contains(&document.name)
            {
                file_names.push(document.name.clone());
            }
        }
        Ok(Some(PublicProjectShareView {
            id: share.id,
            name: project.name,
            instructions: project.instructions,
            default_model: project.default_model,
            session_titles,
            file_names,
            expires_at: share.expires_at,
            created_at: share.created_at,
        }))
    }

    async fn import_project_share(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        token_hash: &str,
    ) -> Result<ProjectView, StoreError> {
        let snapshot = self
            .public_project_share(token_hash)
            .await?
            .ok_or_else(|| StoreError::not_found("project_share", "token"))?;
        let existing = self.projects.lock().unwrap().clone();
        let base_name = snapshot.name.trim();
        let mut name = base_name.to_owned();
        let mut suffix = 1usize;
        while existing.iter().any(|project| project.name == name) {
            name = format!("{base_name} ({suffix})");
            suffix += 1;
        }
        let project = ProjectView {
            id: ProjectId::new(Uuid::new_v4()),
            name,
            instructions: snapshot.instructions,
            default_model: snapshot.default_model,
            repository_url: None,
            visibility: "space".to_owned(),
            created_by_user_id: crate::state::current_actor().map(|actor| actor.user_id),
            role: "owner".to_owned(),
            created_at: timestamp(),
        };
        self.projects.lock().unwrap().push(project.clone());
        Ok(project)
    }

    async fn count_runs_between(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _from: DateTime<Utc>,
        _to: DateTime<Utc>,
    ) -> Result<i64, StoreError> {
        Ok(*self.runs_today.lock().unwrap())
    }

    async fn count_user_runs_between(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        user_id: UserId,
        _from: DateTime<Utc>,
        _to: DateTime<Utc>,
    ) -> Result<i64, StoreError> {
        Ok(*self
            .user_runs_today
            .lock()
            .unwrap()
            .get(&user_id)
            .unwrap_or(&0))
    }

    async fn usage_summary(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _from: DateTime<Utc>,
        _to: DateTime<Utc>,
    ) -> Result<UsageView, StoreError> {
        Ok(*self.usage.lock().unwrap())
    }

    async fn usage_breakdown(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _from: DateTime<Utc>,
        _to: DateTime<Utc>,
    ) -> Result<UsageBreakdownView, StoreError> {
        let total = *self.usage.lock().unwrap();
        Ok(UsageBreakdownView {
            total,
            by_model: vec![UsageModelView {
                provider: "openai".to_owned(),
                model: "gpt-4o".to_owned(),
                input_tokens: total.input_tokens,
                output_tokens: total.output_tokens,
                runs: total.runs,
            }],
            by_day: vec![UsageDayView {
                date: "2026-01-01".to_owned(),
                input_tokens: total.input_tokens,
                output_tokens: total.output_tokens,
                runs: total.runs,
            }],
            by_member: vec![UsageMemberView {
                user_id: Some(UserId::new(Uuid::from_u128(0x0e))),
                display_name: "Owner".to_owned(),
                email: "owner@example.invalid".to_owned(),
                input_tokens: total.input_tokens,
                output_tokens: total.output_tokens,
                runs: total.runs,
            }],
        })
    }

    fn byok_enabled(&self) -> bool {
        self.byok
    }

    async fn create_credential(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        provider: &str,
        base_url: &str,
        label: &str,
        _api_key: &str,
    ) -> Result<CredentialView, StoreError> {
        let view = CredentialView {
            id: credential_id(),
            provider: provider.to_owned(),
            base_url: base_url.to_owned(),
            label: label.to_owned(),
            created_at: timestamp(),
        };
        self.credentials.lock().unwrap().push(StoredCredential {
            view: view.clone(),
            revoked_at: None,
        });
        Ok(view)
    }

    async fn list_credentials(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
    ) -> Result<Vec<CredentialView>, StoreError> {
        let credentials = self.credentials.lock().unwrap();
        Ok(credentials
            .iter()
            .filter(|credential| credential.revoked_at.is_none())
            .map(|credential| credential.view.clone())
            .collect())
    }

    async fn revoke_credential(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        credential_id: Uuid,
    ) -> Result<(), StoreError> {
        let mut credentials = self.credentials.lock().unwrap();
        let credential = credentials
            .iter_mut()
            .find(|credential| credential.view.id == credential_id)
            .ok_or_else(|| StoreError::not_found("credential", credential_id))?;
        // The real `credentials::revoke` stamps `revoked_at` with COALESCE and
        // keeps the row: revoking twice succeeds and keeps the first stamp.
        credential.revoked_at = Some(credential.revoked_at.unwrap_or_else(timestamp));
        Ok(())
    }

    async fn list_collections(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        project_id: Option<ProjectId>,
    ) -> Result<Vec<CollectionView>, StoreError> {
        Ok(self
            .collections
            .lock()
            .unwrap()
            .iter()
            .filter(|collection| project_id.is_none_or(|id| collection.project_id == Some(id)))
            .cloned()
            .collect())
    }

    async fn create_collection(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        project_id: Option<ProjectId>,
        name: &str,
    ) -> Result<CollectionView, StoreError> {
        let view = CollectionView {
            id: collection_id(),
            project_id,
            name: name.to_owned(),
            created_at: timestamp(),
        };
        self.collections.lock().unwrap().push(view.clone());
        Ok(view)
    }

    async fn rename_collection(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        collection_id: CollectionId,
        name: &str,
    ) -> Result<CollectionView, StoreError> {
        let mut collections = self.collections.lock().unwrap();
        let collection = collections
            .iter_mut()
            .find(|collection| collection.id == collection_id)
            .ok_or_else(|| StoreError::not_found("collection", collection_id))?;
        collection.name = name.to_owned();
        Ok(collection.clone())
    }

    async fn delete_collection(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        collection_id: CollectionId,
    ) -> Result<(), StoreError> {
        self.ensure_deletions_allowed()?;
        let mut collections = self.collections.lock().unwrap();
        let before = collections.len();
        collections.retain(|collection| collection.id != collection_id);
        if collections.len() == before {
            return Err(StoreError::not_found("collection", collection_id));
        }
        Ok(())
    }

    async fn list_documents(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        collection_id: Option<CollectionId>,
        project_id: Option<ProjectId>,
    ) -> Result<Vec<DocumentView>, StoreError> {
        let documents = self.documents.lock().unwrap();
        let project_collections: Vec<CollectionId> = self
            .collections
            .lock()
            .unwrap()
            .iter()
            .filter(|collection| {
                project_id.is_none_or(|wanted| collection.project_id == Some(wanted))
            })
            .map(|collection| collection.id)
            .collect();
        Ok(documents
            .iter()
            .filter(|document| {
                collection_id.is_none_or(|wanted| document.collection_id == Some(wanted))
                    && (project_id.is_none()
                        || document
                            .collection_id
                            .is_some_and(|id| project_collections.contains(&id)))
            })
            .cloned()
            .collect())
    }

    async fn create_document(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        new: NewDocumentInput,
    ) -> Result<DocumentView, StoreError> {
        let view = DocumentView {
            id: document_id(),
            collection_id: new.collection_id,
            name: new.name,
            mime: new.mime,
            byte_size: new.byte_size.unwrap_or(new.content.len() as i64),
            object_key: new.object_key,
            status: DocumentStatus::Pending,
            error: None,
            created_at: timestamp(),
        };
        self.documents.lock().unwrap().push(view.clone());
        Ok(view)
    }

    async fn delete_document(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        document_id: DocumentId,
    ) -> Result<(), StoreError> {
        self.ensure_deletions_allowed()?;
        let mut documents = self.documents.lock().unwrap();
        let before = documents.len();
        documents.retain(|document| document.id != document_id);
        if documents.len() == before {
            return Err(StoreError::not_found("document", document_id));
        }
        Ok(())
    }

    async fn list_user_files(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        kind: Option<&str>,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<UserFileView>, StoreError> {
        Ok(self
            .user_files
            .lock()
            .unwrap()
            .iter()
            .filter(|file| kind.is_none_or(|kind| file.kind == kind))
            .skip(usize::try_from(offset.max(0)).unwrap_or(0))
            .take(usize::try_from(limit.clamp(1, 200)).unwrap_or(50))
            .cloned()
            .collect())
    }

    async fn get_user_file(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        id: UserFileId,
    ) -> Result<UserFileView, StoreError> {
        self.user_files
            .lock()
            .unwrap()
            .iter()
            .find(|file| file.id == id)
            .cloned()
            .ok_or_else(|| StoreError::not_found("user_file", id))
    }

    async fn create_user_file(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        input: NewUserFileInput,
    ) -> Result<UserFileView, StoreError> {
        let view = UserFileView {
            id: UserFileId::new(Uuid::new_v4()),
            name: input.name,
            mime: input.mime,
            kind: input.kind,
            byte_size: input.byte_size,
            created_at: timestamp(),
            object_key: input.object_key,
        };
        self.user_files.lock().unwrap().push(view.clone());
        Ok(view)
    }

    async fn delete_user_file(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        id: UserFileId,
    ) -> Result<UserFileView, StoreError> {
        self.ensure_deletions_allowed()?;
        let mut files = self.user_files.lock().unwrap();
        let index = files
            .iter()
            .position(|file| file.id == id)
            .ok_or_else(|| StoreError::not_found("user_file", id))?;
        Ok(files.remove(index))
    }

    async fn create_file_export(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        input: FileExportInput<'_>,
    ) -> Result<UserFileView, StoreError> {
        let file = self
            .user_files
            .lock()
            .unwrap()
            .iter()
            .find(|file| file.id == input.file_id)
            .cloned()
            .ok_or_else(|| StoreError::not_found("user_file", input.file_id))?;
        self.file_exports.lock().unwrap().insert(
            input.token_hash.to_owned(),
            (file.clone(), input.expires_at),
        );
        Ok(file)
    }

    async fn public_file_export(
        &self,
        token_hash: &str,
    ) -> Result<Option<FileExportDownloadView>, StoreError> {
        let stored = self.file_exports.lock().unwrap().get(token_hash).cloned();
        let Some((file, expires_at)) = stored else {
            return Ok(None);
        };
        if expires_at <= Utc::now()
            || !self
                .user_files
                .lock()
                .unwrap()
                .iter()
                .any(|item| item.id == file.id)
        {
            return Ok(None);
        }
        Ok(Some(FileExportDownloadView { file }))
    }

    async fn list_computers(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
    ) -> Result<Vec<ComputerView>, ComputerError> {
        Ok(self
            .computers
            .lock()
            .unwrap()
            .iter()
            .filter(|computer| computer.state != ComputerState::Destroyed)
            .cloned()
            .collect())
    }

    async fn create_computer(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _owner_user_id: UserId,
        input: CreateComputer,
    ) -> Result<ComputerView, ComputerError> {
        if self.computer_quota_reached {
            return Err(ComputerError::QuotaExceeded { limit: 2 });
        }
        let mut computers = self.computers.lock().unwrap();
        let view = ComputerView {
            id: ComputerId::new(Uuid::from_u128(0xc0_0000 + computers.len() as u128 + 1)),
            name: input.name,
            state: ComputerState::Ready,
            image: input.image,
            cpu_limit: input.cpu_limit,
            memory_mb: input.memory_mb,
            expires_at: Some(timestamp()),
            created_at: timestamp(),
        };
        computers.push(view.clone());
        Ok(view)
    }

    async fn get_computer(
        &self,
        _tenant_id: TenantId,
        computer_id: ComputerId,
    ) -> Result<ComputerView, ComputerError> {
        self.computers
            .lock()
            .unwrap()
            .iter()
            .find(|computer| computer.id == computer_id)
            .cloned()
            .ok_or(ComputerError::NotFound(computer_id))
    }

    async fn delete_computer(
        &self,
        _tenant_id: TenantId,
        computer_id: ComputerId,
    ) -> Result<(), ComputerError> {
        if let Some(computer) = self
            .computers
            .lock()
            .unwrap()
            .iter_mut()
            .find(|computer| computer.id == computer_id)
        {
            computer.state = ComputerState::Destroyed;
        }
        Ok(())
    }

    async fn list_environment_profiles(
        &self,
        _tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        include_all: bool,
    ) -> Result<Vec<EnvironmentProfileView>, StoreError> {
        Ok(self
            .environment_profiles
            .lock()
            .unwrap()
            .iter()
            .filter(|profile| {
                profile.space_id == space_id
                    && (include_all
                        || profile.created_by_user_id == Some(user_id)
                        || (profile.published && profile.visibility == "space"))
            })
            .cloned()
            .collect())
    }

    async fn get_environment_profile(
        &self,
        _tenant_id: TenantId,
        space_id: SpaceId,
        id: Uuid,
    ) -> Result<EnvironmentProfileView, StoreError> {
        self.environment_profiles
            .lock()
            .unwrap()
            .iter()
            .find(|profile| profile.id == id && profile.space_id == space_id)
            .cloned()
            .ok_or_else(|| StoreError::not_found("environment_profile", id))
    }

    async fn create_environment_profile(
        &self,
        _tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        input: EnvironmentProfileInput,
    ) -> Result<EnvironmentProfileView, StoreError> {
        let mut profiles = self.environment_profiles.lock().unwrap();
        if profiles.iter().any(|profile| {
            profile.space_id == space_id && profile.name.eq_ignore_ascii_case(&input.name)
        }) {
            return Err(StoreError::Conflict(format!(
                "duplicate environment profile {}",
                input.name
            )));
        }
        let view = EnvironmentProfileView {
            id: Uuid::new_v4(),
            space_id,
            name: input.name,
            description: input.description,
            image: input.image,
            cpu_limit: input.cpu_limit,
            memory_mb: input.memory_mb,
            install_script: input.install_script,
            start_script: input.start_script,
            env_vars: input.env_vars,
            required_secrets: input.required_secrets,
            network_secrets: input.network_secrets,
            vpn_secret: input.vpn_secret,
            allowed_hosts: input.allowed_hosts,
            published: input.published,
            visibility: input.visibility,
            created_by_user_id: Some(user_id),
            can_edit: true,
            created_at: timestamp(),
            updated_at: timestamp(),
        };
        profiles.push(view.clone());
        Ok(view)
    }

    async fn update_environment_profile(
        &self,
        _tenant_id: TenantId,
        space_id: SpaceId,
        id: Uuid,
        input: EnvironmentProfileInput,
    ) -> Result<EnvironmentProfileView, StoreError> {
        let mut profiles = self.environment_profiles.lock().unwrap();
        let profile = profiles
            .iter_mut()
            .find(|profile| profile.id == id && profile.space_id == space_id)
            .ok_or_else(|| StoreError::not_found("environment_profile", id))?;
        profile.name = input.name;
        profile.description = input.description;
        profile.image = input.image;
        profile.cpu_limit = input.cpu_limit;
        profile.memory_mb = input.memory_mb;
        profile.install_script = input.install_script;
        profile.start_script = input.start_script;
        profile.env_vars = input.env_vars;
        profile.required_secrets = input.required_secrets;
        profile.network_secrets = input.network_secrets;
        profile.vpn_secret = input.vpn_secret;
        profile.allowed_hosts = input.allowed_hosts;
        profile.published = input.published;
        profile.visibility = input.visibility;
        profile.updated_at = timestamp();
        Ok(profile.clone())
    }

    async fn delete_environment_profile(
        &self,
        _tenant_id: TenantId,
        space_id: SpaceId,
        id: Uuid,
    ) -> Result<(), StoreError> {
        let mut profiles = self.environment_profiles.lock().unwrap();
        let position = profiles
            .iter()
            .position(|profile| profile.id == id && profile.space_id == space_id)
            .ok_or_else(|| StoreError::not_found("environment_profile", id))?;
        profiles.remove(position);
        Ok(())
    }

    async fn list_environment_secrets(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
    ) -> Result<Vec<EnvironmentSecretView>, StoreError> {
        let mut views = self
            .environment_secrets
            .lock()
            .unwrap()
            .values()
            .map(|(view, _)| view.clone())
            .collect::<Vec<_>>();
        views.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(views)
    }

    async fn upsert_environment_secret(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        name: &str,
        value: &str,
    ) -> Result<EnvironmentSecretView, StoreError> {
        let mut secrets = self.environment_secrets.lock().unwrap();
        if let Some((view, stored)) = secrets.get_mut(name) {
            stored.clear();
            stored.push_str(value);
            view.updated_at = timestamp();
            return Ok(view.clone());
        }
        let view = EnvironmentSecretView {
            id: Uuid::new_v4(),
            name: name.to_owned(),
            created_at: timestamp(),
            updated_at: timestamp(),
        };
        secrets.insert(name.to_owned(), (view.clone(), value.to_owned()));
        Ok(view)
    }

    async fn delete_environment_secret(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        name: &str,
    ) -> Result<(), StoreError> {
        self.environment_secrets
            .lock()
            .unwrap()
            .remove(name)
            .map(|_| ())
            .ok_or_else(|| StoreError::not_found("environment_secret", name))
    }

    async fn resolve_environment_secrets(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        names: &[String],
    ) -> Result<BTreeMap<String, String>, StoreError> {
        let secrets = self.environment_secrets.lock().unwrap();
        Ok(names
            .iter()
            .filter_map(|name| {
                secrets
                    .get(name)
                    .map(|(_, value)| (name.clone(), value.clone()))
            })
            .collect())
    }

    async fn resolve_computer_network_secrets(
        &self,
        _tenant_id: TenantId,
        _computer_id: ComputerId,
        names: &[String],
    ) -> Result<BTreeMap<String, String>, StoreError> {
        let secrets = self.environment_secrets.lock().unwrap();
        Ok(names
            .iter()
            .filter_map(|name| {
                secrets
                    .get(name)
                    .map(|(_, value)| (name.clone(), value.clone()))
            })
            .collect())
    }

    async fn list_approvals(
        &self,
        _tenant_id: TenantId,
        run_id: RunId,
    ) -> Result<Vec<ApprovalView>, StoreError> {
        Ok(self
            .approvals
            .lock()
            .unwrap()
            .iter()
            .filter(|approval| approval.run_id == run_id)
            .cloned()
            .collect())
    }

    async fn decide_approval(
        &self,
        _tenant_id: TenantId,
        approval_id: ApprovalId,
        status: ApprovalStatus,
        _decided_by: UserId,
    ) -> Result<ApprovalView, StoreError> {
        let mut approvals = self.approvals.lock().unwrap();
        let approval = approvals
            .iter_mut()
            .find(|approval| approval.id == approval_id)
            .ok_or_else(|| StoreError::not_found("approval", approval_id))?;
        approval.status = status;
        approval.decided_at = Some(timestamp());
        Ok(approval.clone())
    }

    async fn search_knowledge(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        request: KnowledgeSearchRequest,
    ) -> Result<Vec<SearchHitView>, StoreError> {
        let hits = self.hits.lock().unwrap();
        Ok(hits
            .iter()
            .filter(|hit| hit.content.contains(&request.query))
            .take(request.top_k.max(0) as usize)
            .cloned()
            .collect())
    }

    async fn get_citation(
        &self,
        _tenant_id: TenantId,
        chunk_id: ChunkId,
    ) -> Result<CitationView, StoreError> {
        self.hits
            .lock()
            .unwrap()
            .iter()
            .find(|hit| hit.chunk_id == chunk_id)
            .map(|hit| CitationView {
                chunk_id: hit.chunk_id,
                document_id: hit.document_id,
                document_name: hit.document_name.clone(),
                content: hit.content.clone(),
                page: hit.page,
                char_offset: hit.char_offset,
            })
            .ok_or_else(|| StoreError::not_found("chunk", chunk_id))
    }

    async fn list_memories(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        user_id: UserId,
    ) -> Result<Vec<MemoryView>, StoreError> {
        Ok(self
            .memories
            .lock()
            .unwrap()
            .iter()
            .filter(|memory| {
                memory.scope != lanting_store::MemoryScope::User || memory.user_id == Some(user_id)
            })
            .cloned()
            .collect())
    }

    async fn create_memory(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        user_id: UserId,
        input: NewMemoryInput,
    ) -> Result<MemoryView, StoreError> {
        let view = MemoryView {
            id: lanting_store::MemoryId::new(Uuid::from_u128(0xbeef)),
            scope: input.scope,
            content: input.content,
            pinned: input.pinned,
            project_id: input.project_id,
            user_id: (input.scope == lanting_store::MemoryScope::User).then_some(user_id),
            source_session_id: None,
            source_message_id: None,
            created_at: timestamp(),
            updated_at: timestamp(),
        };
        self.memories.lock().unwrap().push(view.clone());
        Ok(view)
    }

    async fn update_memory(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        user_id: UserId,
        memory_id: lanting_store::MemoryId,
        patch: MemoryPatch,
    ) -> Result<MemoryView, StoreError> {
        let mut memories = self.memories.lock().unwrap();
        let memory = memories
            .iter_mut()
            .find(|memory| {
                memory.id == memory_id
                    && (memory.scope != lanting_store::MemoryScope::User
                        || memory.user_id == Some(user_id))
            })
            .ok_or_else(|| StoreError::not_found("memory", memory_id))?;
        if let Some(content) = patch.content {
            memory.content = content;
        }
        if let Some(pinned) = patch.pinned {
            memory.pinned = pinned;
        }
        Ok(memory.clone())
    }

    async fn delete_memory(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        user_id: UserId,
        memory_id: lanting_store::MemoryId,
    ) -> Result<(), StoreError> {
        self.ensure_deletions_allowed()?;
        let mut memories = self.memories.lock().unwrap();
        let index = memories
            .iter()
            .position(|memory| {
                memory.id == memory_id
                    && (memory.scope != lanting_store::MemoryScope::User
                        || memory.user_id == Some(user_id))
            })
            .ok_or_else(|| StoreError::not_found("memory", memory_id))?;
        memories.remove(index);
        Ok(())
    }

    async fn list_agents(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        user_id: UserId,
    ) -> Result<Vec<AgentView>, StoreError> {
        let mut agents = self.agents.lock().unwrap().clone();
        agents.retain(|agent| {
            agent.visibility == "team" || agent.created_by_user_id == Some(user_id)
        });
        let connections = self.agent_action_oauth_connections.lock().unwrap();
        for agent in &mut agents {
            for action in &mut agent.actions {
                if action.auth_type == lanting_store::agent_actions::AgentActionAuthType::OAuth {
                    action.oauth_connected = connections
                        .get(&(agent.id, action.name.clone(), user_id))
                        .copied()
                        .unwrap_or(false);
                }
            }
        }
        Ok(agents)
    }

    async fn draft_agent(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        description: &str,
        model: Option<&str>,
    ) -> Result<AgentDraftView, AgentDraftError> {
        Ok(AgentDraftView {
            name: "Paper Scout".to_owned(),
            description: description.to_owned(),
            system_prompt: "Find reliable papers and cite every claim.".to_owned(),
            conversation_starters: vec![
                "Find recent papers".to_owned(),
                "Summarize this paper".to_owned(),
            ],
            model: model.unwrap_or("mock-model").to_owned(),
        })
    }

    async fn create_agent(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        user_id: UserId,
        input: NewAgentInput,
    ) -> Result<AgentView, StoreError> {
        let actions = mock_agent_actions(input.actions, &[]);
        let view = AgentView {
            id: lanting_store::AgentId::new(Uuid::from_u128(0xa6e17)),
            role: input.role,
            name: input.name,
            description: input.description,
            system_prompt: input.system_prompt,
            model: input.model,
            tools: input.tools,
            skills: input.skills,
            mcp_server_ids: input.mcp_server_ids,
            budget: input.budget.unwrap_or_else(|| json!({})),
            conversation_starters: input.conversation_starters,
            knowledge_collection_ids: input.knowledge_collection_ids,
            actions,
            version: 1,
            enabled: true,
            visibility: input.visibility,
            created_by_user_id: Some(user_id),
            created_at: timestamp(),
            updated_at: timestamp(),
        };
        self.agents.lock().unwrap().push(view.clone());
        self.record_agent_version(&view, Some(user_id));
        Ok(view)
    }

    async fn update_agent(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        user_id: UserId,
        agent_id: lanting_store::AgentId,
        patch: AgentPatch,
    ) -> Result<AgentView, StoreError> {
        let mut agents = self.agents.lock().unwrap();
        let agent = agents
            .iter_mut()
            .find(|agent| agent.id == agent_id)
            .ok_or_else(|| StoreError::not_found("agent", agent_id))?;
        if let Some(name) = patch.name {
            agent.name = name;
        }
        if let Some(role) = patch.role {
            agent.role = role;
        }
        if let Some(description) = patch.description {
            agent.description = description;
        }
        if let Some(system_prompt) = patch.system_prompt {
            agent.system_prompt = system_prompt;
        }
        if let Some(model) = patch.model {
            agent.model = model;
        }
        if let Some(tools) = patch.tools {
            agent.tools = tools;
        }
        if let Some(skills) = patch.skills {
            agent.skills = skills;
        }
        if let Some(mcp_server_ids) = patch.mcp_server_ids {
            agent.mcp_server_ids = mcp_server_ids;
        }
        if let Some(budget) = patch.budget {
            agent.budget = budget;
        }
        if let Some(starters) = patch.conversation_starters {
            agent.conversation_starters = starters;
        }
        if let Some(collections) = patch.knowledge_collection_ids {
            agent.knowledge_collection_ids = collections;
        }
        if let Some(actions) = patch.actions {
            agent.actions = mock_agent_actions(actions, &agent.actions);
        }
        if let Some(enabled) = patch.enabled {
            agent.enabled = enabled;
        }
        if let Some(visibility) = patch.visibility {
            agent.visibility = visibility;
        }
        agent.version += 1;
        agent.updated_at = timestamp();
        let updated = agent.clone();
        drop(agents);
        self.record_agent_version(&updated, Some(user_id));
        self.sync_agent_store_snapshot(&updated);
        Ok(updated)
    }

    async fn list_agent_versions(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        agent_id: lanting_store::AgentId,
    ) -> Result<Vec<AgentVersionView>, StoreError> {
        let mut versions = self
            .agent_versions
            .lock()
            .unwrap()
            .iter()
            .filter(|version| version.agent_id == agent_id)
            .cloned()
            .collect::<Vec<_>>();
        versions.sort_by_key(|version| std::cmp::Reverse(version.version));
        Ok(versions)
    }

    async fn restore_agent_version(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        user_id: UserId,
        agent_id: lanting_store::AgentId,
        version: i32,
    ) -> Result<AgentView, StoreError> {
        let snapshot = self
            .agent_versions
            .lock()
            .unwrap()
            .iter()
            .find(|item| item.agent_id == agent_id && item.version == version)
            .cloned()
            .ok_or_else(|| StoreError::not_found("agent_version", version))?;
        let mut agents = self.agents.lock().unwrap();
        let agent = agents
            .iter_mut()
            .find(|agent| agent.id == agent_id)
            .ok_or_else(|| StoreError::not_found("agent", agent_id))?;
        agent.name = snapshot.name;
        agent.role = snapshot.role;
        agent.description = snapshot.description;
        agent.system_prompt = snapshot.system_prompt;
        agent.model = snapshot.model;
        agent.tools = snapshot.tools;
        agent.skills = snapshot.skills;
        agent.mcp_server_ids = snapshot.mcp_server_ids;
        agent.budget = snapshot.budget;
        agent.conversation_starters = snapshot.conversation_starters;
        agent.knowledge_collection_ids = snapshot.knowledge_collection_ids;
        agent.actions = snapshot.actions;
        agent.version += 1;
        agent.updated_at = timestamp();
        let restored = agent.clone();
        drop(agents);
        self.record_agent_version(&restored, Some(user_id));
        self.sync_agent_store_snapshot(&restored);
        Ok(restored)
    }

    async fn create_agent_share(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        agent_id: lanting_store::AgentId,
        token_hash: &str,
        expires_at: Option<DateTime<Utc>>,
    ) -> Result<AgentShareView, StoreError> {
        if !self
            .agents
            .lock()
            .unwrap()
            .iter()
            .any(|agent| agent.id == agent_id)
        {
            return Err(StoreError::not_found("agent", agent_id));
        }
        let view = AgentShareView {
            id: Uuid::new_v4(),
            agent_id,
            expires_at,
            revoked_at: None,
            created_at: timestamp(),
        };
        self.agent_shares
            .lock()
            .unwrap()
            .push((view.clone(), token_hash.to_owned()));
        Ok(view)
    }

    async fn list_agent_shares(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        agent_id: lanting_store::AgentId,
    ) -> Result<Vec<AgentShareView>, StoreError> {
        Ok(self
            .agent_shares
            .lock()
            .unwrap()
            .iter()
            .filter(|(share, _)| share.agent_id == agent_id)
            .map(|(share, _)| share.clone())
            .collect())
    }

    async fn revoke_agent_share(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        share_id: Uuid,
    ) -> Result<AgentShareView, StoreError> {
        let mut shares = self.agent_shares.lock().unwrap();
        let (share, _) = shares
            .iter_mut()
            .find(|(share, _)| share.id == share_id)
            .ok_or_else(|| StoreError::not_found("agent_share", share_id))?;
        share.revoked_at = Some(timestamp());
        Ok(share.clone())
    }

    async fn public_agent_share(
        &self,
        token_hash: &str,
    ) -> Result<Option<PublicAgentShareView>, StoreError> {
        let Some((share, _)) = self
            .agent_shares
            .lock()
            .unwrap()
            .iter()
            .find(|(share, hash)| {
                hash == token_hash
                    && share.revoked_at.is_none()
                    && share.expires_at.is_none_or(|expiry| expiry > Utc::now())
            })
            .cloned()
        else {
            return Ok(None);
        };
        let Some(agent) = self
            .agents
            .lock()
            .unwrap()
            .iter()
            .find(|agent| agent.id == share.agent_id)
            .cloned()
        else {
            return Ok(None);
        };
        Ok(Some(PublicAgentShareView {
            id: share.id,
            name: agent.name,
            description: agent.description,
            conversation_starters: agent.conversation_starters,
            model: agent.model,
            tools: agent.tools,
            skills: agent.skills,
            actions: agent
                .actions
                .iter()
                .map(|action| action.name.clone())
                .collect(),
            version: agent.version,
            expires_at: share.expires_at,
            created_at: share.created_at,
        }))
    }

    async fn install_agent_share(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        user_id: UserId,
        token_hash: &str,
    ) -> Result<AgentView, StoreError> {
        let Some((share, _)) = self
            .agent_shares
            .lock()
            .unwrap()
            .iter()
            .find(|(share, hash)| {
                hash == token_hash
                    && share.revoked_at.is_none()
                    && share.expires_at.is_none_or(|expiry| expiry > Utc::now())
            })
            .cloned()
        else {
            return Err(StoreError::not_found("agent_share", "token"));
        };
        let source = self
            .agents
            .lock()
            .unwrap()
            .iter()
            .find(|agent| agent.id == share.agent_id)
            .cloned()
            .ok_or_else(|| StoreError::not_found("agent", share.agent_id))?;
        let existing = self.agents.lock().unwrap().clone();
        let mut name = source.name.clone();
        let mut suffix = 1usize;
        while existing.iter().any(|agent| agent.name == name) {
            name = format!("{} ({suffix})", source.name);
            suffix += 1;
        }
        let actions = source
            .actions
            .into_iter()
            .map(|mut action| {
                action.has_auth_secret = false;
                action
            })
            .collect();
        let installed = AgentView {
            id: lanting_store::AgentId::new(Uuid::new_v4()),
            role: source.role,
            name,
            description: source.description,
            system_prompt: source.system_prompt,
            model: source.model,
            tools: source.tools,
            skills: source.skills,
            mcp_server_ids: Vec::new(),
            budget: source.budget,
            conversation_starters: source.conversation_starters,
            knowledge_collection_ids: Vec::new(),
            actions,
            version: 1,
            enabled: true,
            visibility: "team".to_owned(),
            created_by_user_id: Some(user_id),
            created_at: timestamp(),
            updated_at: timestamp(),
        };
        self.agents.lock().unwrap().push(installed.clone());
        self.record_agent_version(&installed, Some(user_id));
        Ok(installed)
    }

    async fn delete_agent(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        agent_id: lanting_store::AgentId,
    ) -> Result<(), StoreError> {
        self.ensure_deletions_allowed()?;
        let mut agents = self.agents.lock().unwrap();
        let before = agents.len();
        agents.retain(|agent| agent.id != agent_id);
        if agents.len() == before {
            return Err(StoreError::not_found("agent", agent_id));
        }
        self.agent_versions
            .lock()
            .unwrap()
            .retain(|version| version.agent_id != agent_id);
        self.agent_shares
            .lock()
            .unwrap()
            .retain(|(share, _)| share.agent_id != agent_id);
        self.agent_store_listings
            .lock()
            .unwrap()
            .retain(|(_, snapshot)| snapshot.id != agent_id);
        let live_listings = self
            .agent_store_listings
            .lock()
            .unwrap()
            .iter()
            .map(|(listing, _)| listing.id)
            .collect::<HashSet<_>>();
        self.agent_store_favorites
            .lock()
            .unwrap()
            .retain(|(_, listing_id)| live_listings.contains(listing_id));
        self.agent_store_metrics
            .lock()
            .unwrap()
            .retain(|(listing_id, _, _, _)| live_listings.contains(listing_id));
        self.agent_store_installations
            .lock()
            .unwrap()
            .retain(|_, installed_id| *installed_id != agent_id);
        Ok(())
    }

    async fn publish_agent_store_listing(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        agent_id: AgentId,
        category: &str,
        tags: &[String],
    ) -> Result<AgentStoreListingView, StoreError> {
        let agent = self
            .agents
            .lock()
            .unwrap()
            .iter()
            .find(|agent| agent.id == agent_id)
            .cloned()
            .ok_or_else(|| StoreError::not_found("agent", agent_id))?;
        if !agent.enabled {
            return Err(StoreError::Conflict(
                "disabled Agents cannot be published to the store".to_owned(),
            ));
        }
        if agent.visibility != "team" {
            return Err(StoreError::Conflict(
                "share this Agent with the team before publishing it to the market".to_owned(),
            ));
        }
        let profile = self.builder_profile.lock().unwrap().clone();
        let mut listings = self.agent_store_listings.lock().unwrap();
        let existing = listings
            .iter()
            .position(|(_, snapshot)| snapshot.id == agent.id);
        let listing = AgentStoreListingView {
            id: existing
                .map(|index| listings[index].0.id)
                .unwrap_or_else(|| AgentListingId::new(Uuid::new_v4())),
            name: agent.name.clone(),
            role: agent.role.clone(),
            description: agent.description.clone(),
            creator_name: profile.display_name,
            creator_website: profile.website_url,
            creator_domain: profile.domain,
            creator_domain_verified: profile.domain_verified,
            category: category.to_owned(),
            tags: tags.to_vec(),
            model: agent.model.clone(),
            tools: agent.tools.clone(),
            skills: agent.skills.clone(),
            mcp_servers: agent
                .mcp_server_ids
                .iter()
                .map(ToString::to_string)
                .collect(),
            conversation_starters: agent.conversation_starters.clone(),
            actions: agent
                .actions
                .iter()
                .map(|action| action.name.clone())
                .collect(),
            version: agent.version,
            install_count: existing
                .map(|index| listings[index].0.install_count)
                .unwrap_or(0),
            run_count: existing
                .map(|index| listings[index].0.run_count)
                .unwrap_or(0),
            published: true,
            installed: false,
            installed_version: None,
            update_available: false,
            favorited: false,
            published_at: existing
                .map(|index| listings[index].0.published_at)
                .unwrap_or_else(timestamp),
            updated_at: timestamp(),
        };
        if let Some(index) = existing {
            listings[index] = (listing.clone(), agent);
        } else {
            listings.push((listing.clone(), agent));
        }
        Ok(listing)
    }

    async fn get_agent_store_listing(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        agent_id: AgentId,
    ) -> Result<Option<AgentStoreListingView>, StoreError> {
        Ok(self
            .agent_store_listings
            .lock()
            .unwrap()
            .iter()
            .find(|(_, snapshot)| snapshot.id == agent_id)
            .map(|(listing, _)| listing.clone()))
    }

    async fn unpublish_agent_store_listing(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        agent_id: AgentId,
    ) -> Result<AgentStoreListingView, StoreError> {
        let mut listings = self.agent_store_listings.lock().unwrap();
        let (listing, _) = listings
            .iter_mut()
            .find(|(_, snapshot)| snapshot.id == agent_id)
            .ok_or_else(|| StoreError::not_found("agent_listing", agent_id))?;
        listing.published = false;
        listing.updated_at = timestamp();
        Ok(listing.clone())
    }

    async fn list_agent_store(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        user_id: UserId,
        filter: AgentStoreFilter,
    ) -> Result<Vec<AgentStoreListingView>, StoreError> {
        let query = filter.query.to_lowercase();
        let installations = self.agent_store_installations.lock().unwrap();
        let favorites = self.agent_store_favorites.lock().unwrap();
        let mut listings = self
            .agent_store_listings
            .lock()
            .unwrap()
            .iter()
            .filter(|(listing, _)| listing.published)
            .filter(|(listing, _)| {
                !filter.favorites_only || favorites.contains(&(user_id, listing.id))
            })
            .filter(|(listing, _)| {
                filter
                    .category
                    .as_deref()
                    .is_none_or(|category| listing.category == category)
            })
            .filter(|(listing, _)| {
                query.is_empty()
                    || listing.name.to_lowercase().contains(&query)
                    || listing.description.to_lowercase().contains(&query)
                    || listing.creator_name.to_lowercase().contains(&query)
                    || listing
                        .tags
                        .iter()
                        .any(|tag| tag.to_lowercase().contains(&query))
            })
            .map(|(listing, _)| {
                let mut listing = listing.clone();
                listing.installed = installations.contains_key(&listing.id);
                listing.favorited = favorites.contains(&(user_id, listing.id));
                listing
            })
            .collect::<Vec<_>>();
        match filter.sort {
            AgentStoreSort::Popular => listings.sort_by(|left, right| {
                right
                    .install_count
                    .cmp(&left.install_count)
                    .then_with(|| right.run_count.cmp(&left.run_count))
                    .then_with(|| right.published_at.cmp(&left.published_at))
            }),
            AgentStoreSort::Newest => listings.sort_by(|left, right| {
                right
                    .published_at
                    .cmp(&left.published_at)
                    .then_with(|| right.install_count.cmp(&left.install_count))
            }),
        }
        let offset = usize::try_from(filter.offset.max(0)).unwrap_or(0);
        let limit = usize::try_from(filter.limit.clamp(1, 50)).unwrap_or(20);
        Ok(listings.into_iter().skip(offset).take(limit).collect())
    }

    async fn get_public_agent_store_listing(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        user_id: UserId,
        listing_id: AgentListingId,
    ) -> Result<AgentStoreListingView, StoreError> {
        let installations = self.agent_store_installations.lock().unwrap();
        let favorites = self.agent_store_favorites.lock().unwrap();
        let mut listing = self
            .agent_store_listings
            .lock()
            .unwrap()
            .iter()
            .find(|(listing, _)| listing.id == listing_id && listing.published)
            .map(|(listing, _)| listing.clone())
            .ok_or_else(|| StoreError::not_found("agent_listing", listing_id))?;
        listing.installed = installations.contains_key(&listing_id);
        listing.favorited = favorites.contains(&(user_id, listing_id));
        Ok(listing)
    }

    async fn get_public_agent_store_listing_anonymous(
        &self,
        listing_id: AgentListingId,
    ) -> Result<AgentStoreListingView, StoreError> {
        let mut listing = self
            .agent_store_listings
            .lock()
            .unwrap()
            .iter()
            .find(|(listing, _)| listing.id == listing_id && listing.published)
            .map(|(listing, _)| listing.clone())
            .ok_or_else(|| StoreError::not_found("agent_listing", listing_id))?;
        listing.installed = false;
        listing.favorited = false;
        Ok(listing)
    }

    async fn install_agent_store_listing(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        user_id: UserId,
        listing_id: AgentListingId,
    ) -> Result<AgentView, StoreError> {
        if let Some(installed_id) = self
            .agent_store_installations
            .lock()
            .unwrap()
            .get(&listing_id)
            .copied()
            && let Some(agent) = self
                .agents
                .lock()
                .unwrap()
                .iter()
                .find(|agent| agent.id == installed_id)
                .cloned()
        {
            return Ok(agent);
        }
        let (_listing, snapshot) = self
            .agent_store_listings
            .lock()
            .unwrap()
            .iter()
            .find(|(listing, _)| listing.id == listing_id && listing.published)
            .cloned()
            .ok_or_else(|| StoreError::not_found("agent_listing", listing_id))?;
        let mut agents = self.agents.lock().unwrap();
        let base_name = snapshot.name.trim();
        let mut name = base_name.to_owned();
        let mut suffix = 1usize;
        while agents.iter().any(|agent| agent.name == name) {
            name = format!("{base_name} ({suffix})");
            suffix += 1;
        }
        let mut actions = snapshot.actions.clone();
        for action in &mut actions {
            action.has_auth_secret = false;
            action.has_oauth_client_secret = false;
            action.oauth_connected = false;
        }
        let installed = AgentView {
            id: AgentId::new(Uuid::new_v4()),
            role: snapshot.role,
            name,
            description: snapshot.description,
            system_prompt: snapshot.system_prompt,
            model: snapshot.model,
            tools: snapshot.tools,
            skills: snapshot.skills,
            mcp_server_ids: Vec::new(),
            budget: snapshot.budget,
            conversation_starters: snapshot.conversation_starters,
            knowledge_collection_ids: Vec::new(),
            actions,
            version: 1,
            enabled: true,
            visibility: "team".to_owned(),
            created_by_user_id: Some(user_id),
            created_at: timestamp(),
            updated_at: timestamp(),
        };
        agents.push(installed.clone());
        drop(agents);
        self.record_agent_version(&installed, Some(user_id));
        self.agent_store_installations
            .lock()
            .unwrap()
            .insert(listing_id, installed.id);
        let mut listings = self.agent_store_listings.lock().unwrap();
        if let Some((listing, _)) = listings
            .iter_mut()
            .find(|(candidate, _)| candidate.id == listing_id)
        {
            listing.install_count += 1;
            listing.updated_at = timestamp();
        }
        drop(listings);
        self.record_agent_store_metric(listing_id, 1, 0);
        Ok(installed)
    }

    async fn set_agent_store_favorite(
        &self,
        _tenant_id: TenantId,
        user_id: UserId,
        listing_id: AgentListingId,
        favorite: bool,
    ) -> Result<bool, StoreError> {
        if !self
            .agent_store_listings
            .lock()
            .unwrap()
            .iter()
            .any(|(listing, _)| listing.id == listing_id && listing.published)
        {
            return Err(StoreError::not_found("agent_listing", listing_id));
        }
        let mut favorites = self.agent_store_favorites.lock().unwrap();
        if favorite {
            favorites.insert((user_id, listing_id));
        } else {
            favorites.remove(&(user_id, listing_id));
        }
        Ok(favorite)
    }

    async fn get_agent_store_analytics(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        agent_id: AgentId,
        days: i64,
    ) -> Result<AgentStoreAnalyticsView, StoreError> {
        let days = days.clamp(1, 90);
        let listing = self
            .agent_store_listings
            .lock()
            .unwrap()
            .iter()
            .find(|(_, snapshot)| snapshot.id == agent_id)
            .map(|(listing, _)| listing.clone())
            .ok_or_else(|| StoreError::not_found("agent_listing", agent_id))?;
        let today = Utc::now().date_naive();
        let since = today - chrono::Duration::days(days - 1);
        let metrics = self.agent_store_metrics.lock().unwrap();
        let daily = (0..days)
            .map(|offset| {
                let day = since + chrono::Duration::days(offset);
                let (installs, runs) = metrics
                    .iter()
                    .find(|(id, stored_day, _, _)| *id == listing.id && *stored_day == day)
                    .map(|(_, _, installs, runs)| (*installs, *runs))
                    .unwrap_or((0, 0));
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
        _tenant_id: TenantId,
        _space_id: SpaceId,
        user_id: UserId,
        agent_id: AgentId,
        action_name: &str,
        _redirect_uri: &str,
    ) -> Result<AgentActionOAuthStart, AgentActionOAuthError> {
        let agents = self.agents.lock().unwrap();
        let agent = agents
            .iter()
            .find(|agent| agent.id == agent_id)
            .ok_or_else(|| StoreError::not_found("agent", agent_id))?;
        let action = agent
            .actions
            .iter()
            .find(|action| action.name == action_name)
            .ok_or_else(|| StoreError::not_found("agent_action", action_name))?;
        if action.auth_type != lanting_store::agent_actions::AgentActionAuthType::OAuth {
            return Err(AgentActionOAuthError::Config(
                "this Agent Action is not configured for OAuth".to_owned(),
            ));
        }
        self.agent_action_oauth_pending.lock().unwrap().insert(
            "test-agent-state".to_owned(),
            (agent_id, action_name.to_owned(), user_id),
        );
        Ok(AgentActionOAuthStart {
            authorization_url:
                "https://auth.example.invalid/authorize?state=test-agent-state&code_challenge=abc"
                    .to_owned(),
            expires_at: timestamp(),
        })
    }

    async fn complete_agent_action_oauth(
        &self,
        code: &str,
        state: &str,
    ) -> Result<AgentActionOAuthCompletion, AgentActionOAuthError> {
        if code != "test-code" || state != "test-agent-state" {
            return Err(AgentActionOAuthError::InvalidState);
        }
        let (agent_id, action_name, user_id) = self
            .agent_action_oauth_pending
            .lock()
            .unwrap()
            .remove(state)
            .ok_or(AgentActionOAuthError::InvalidState)?;
        let mut agents = self.agents.lock().unwrap();
        let agent = agents
            .iter_mut()
            .find(|agent| agent.id == agent_id)
            .ok_or(AgentActionOAuthError::InvalidState)?;
        let action = agent
            .actions
            .iter_mut()
            .find(|action| action.name == action_name)
            .ok_or(AgentActionOAuthError::InvalidState)?;
        action.oauth_connected = true;
        let name = agent.name.clone();
        self.agent_action_oauth_connections
            .lock()
            .unwrap()
            .insert((agent_id, action_name.clone(), user_id), true);
        Ok(AgentActionOAuthCompletion {
            agent_id,
            action_name,
            name,
            connected_at: timestamp(),
        })
    }

    async fn disconnect_agent_action_oauth(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        user_id: UserId,
        agent_id: AgentId,
        action_name: &str,
    ) -> Result<AgentView, StoreError> {
        let mut agents = self.agents.lock().unwrap();
        let agent = agents
            .iter_mut()
            .find(|agent| agent.id == agent_id)
            .ok_or_else(|| StoreError::not_found("agent", agent_id))?;
        let action = agent
            .actions
            .iter_mut()
            .find(|action| action.name == action_name)
            .ok_or_else(|| StoreError::not_found("agent_action", action_name))?;
        if action.auth_type != lanting_store::agent_actions::AgentActionAuthType::OAuth {
            return Err(StoreError::Conflict(
                "this Agent Action is not configured for OAuth".to_owned(),
            ));
        }
        action.oauth_connected = false;
        self.agent_action_oauth_connections
            .lock()
            .unwrap()
            .insert((agent_id, action_name.to_owned(), user_id), false);
        Ok(agent.clone())
    }

    async fn list_mcp_servers(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        user_id: UserId,
    ) -> Result<Vec<McpServerView>, StoreError> {
        let servers = self.mcp_servers.lock().unwrap();
        Ok(servers
            .iter()
            .cloned()
            .map(|mut server| {
                self.apply_mcp_accounts(&mut server, user_id);
                server
            })
            .collect())
    }

    async fn create_mcp_server(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        input: NewMcpServerInput,
    ) -> Result<McpServerView, StoreError> {
        let mut servers = self.mcp_servers.lock().unwrap();
        let view = McpServerView {
            id: McpServerId::new(Uuid::from_u128(0x4d_0000 + servers.len() as u128 + 1)),
            name: input.name,
            transport: input.transport,
            endpoint: input.endpoint,
            command: input.command,
            args: input.args,
            has_bearer: input.bearer.is_some(),
            oauth_enabled: input.oauth_enabled,
            oauth_connected: false,
            oauth_connections: Vec::new(),
            oauth_default_connection_id: None,
            oauth_expires_at: None,
            oauth_scope: None,
            allowed_tools: input.allowed_tools,
            approval_policy: input.approval_policy,
            enabled: input.enabled,
            created_at: timestamp(),
            updated_at: timestamp(),
        };
        servers.push(view.clone());
        Ok(view)
    }

    async fn update_mcp_server(
        &self,
        _tenant_id: TenantId,
        user_id: UserId,
        id: McpServerId,
        patch: McpServerPatchInput,
    ) -> Result<McpServerView, StoreError> {
        let mut servers = self.mcp_servers.lock().unwrap();
        let server = servers
            .iter_mut()
            .find(|server| server.id == id)
            .ok_or_else(|| StoreError::not_found("mcp_server", id))?;
        if let Some(endpoint) = patch.endpoint {
            server.endpoint = Some(endpoint);
        }
        if let Some(command) = patch.command {
            server.command = Some(command);
        }
        if let Some(args) = patch.args {
            server.args = args;
        }
        if let Some(allowed_tools) = patch.allowed_tools {
            server.allowed_tools = allowed_tools;
        }
        if let Some(approval_policy) = patch.approval_policy {
            server.approval_policy = approval_policy;
        }
        if let Some(enabled) = patch.enabled {
            server.enabled = enabled;
        }
        if let Some(oauth_enabled) = patch.oauth_enabled {
            server.oauth_enabled = oauth_enabled;
        }
        self.apply_mcp_accounts(server, user_id);
        server.updated_at = timestamp();
        Ok(server.clone())
    }

    async fn delete_mcp_server(
        &self,
        _tenant_id: TenantId,
        id: McpServerId,
    ) -> Result<(), StoreError> {
        let mut servers = self.mcp_servers.lock().unwrap();
        let before = servers.len();
        servers.retain(|server| server.id != id);
        if servers.len() == before {
            return Err(StoreError::not_found("mcp_server", id));
        }
        Ok(())
    }

    async fn call_mcp_app_tool(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        name: &str,
        arguments: Value,
        approved: bool,
    ) -> Result<Value, McpAppCallError> {
        let rest = name
            .strip_prefix("mcp:")
            .ok_or_else(|| McpAppCallError::InvalidName(name.to_owned()))?;
        let (server_name, tool_name) = rest
            .split_once(':')
            .ok_or_else(|| McpAppCallError::InvalidName(name.to_owned()))?;
        let servers = self.mcp_servers.lock().unwrap();
        let server = servers
            .iter()
            .find(|server| server.name == server_name)
            .ok_or_else(|| McpAppCallError::NotFound(server_name.to_owned()))?;
        if !server.enabled
            || (!server.allowed_tools.is_empty()
                && !server.allowed_tools.iter().any(|tool| tool == tool_name))
        {
            return Err(McpAppCallError::NotAllowed(tool_name.to_owned()));
        }
        if server.approval_policy == "deny" {
            return Err(McpAppCallError::NotAllowed(tool_name.to_owned()));
        }
        if server.approval_policy == "ask" && !approved {
            return Err(McpAppCallError::ApprovalRequired(tool_name.to_owned()));
        }
        Ok(json!({
            "content": [{"type": "text", "text": format!("called {tool_name}")}],
            "structuredContent": {"arguments": arguments},
            "isError": false
        }))
    }

    async fn start_mcp_oauth(
        &self,
        input: McpOAuthStartInput<'_>,
    ) -> Result<McpOAuthStart, McpOAuthError> {
        let McpOAuthStartInput {
            user_id,
            server_id: id,
            label,
            account_hint,
            ..
        } = input;
        if !self
            .mcp_servers
            .lock()
            .unwrap()
            .iter()
            .any(|server| server.id == id && server.oauth_enabled)
        {
            return Err(McpOAuthError::Config(
                "OAuth is not enabled for this MCP server".to_owned(),
            ));
        }
        let accounts = self
            .mcp_oauth_connections
            .lock()
            .unwrap()
            .get(&(id, user_id))
            .cloned()
            .unwrap_or_default();
        let label = label
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                if accounts.is_empty() {
                    "默认账号".to_owned()
                } else {
                    format!("账号 {}", accounts.len() + 1)
                }
            });
        if accounts.iter().any(|account| account.label == label) {
            return Err(McpOAuthError::Config(
                "an MCP account with this label already exists".to_owned(),
            ));
        }
        let connection_id = Uuid::new_v4();
        self.mcp_oauth_pending.lock().unwrap().insert(
            "test-state".to_owned(),
            MockMcpOAuthPending {
                user_id,
                server_id: id,
                connection_id,
                label,
                account_hint: account_hint
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .unwrap_or("")
                    .to_owned(),
            },
        );
        Ok(McpOAuthStart {
            authorization_url:
                "https://auth.example.invalid/authorize?state=test-state&code_challenge=abc"
                    .to_owned(),
            expires_at: timestamp(),
        })
    }

    async fn complete_mcp_oauth(
        &self,
        code: &str,
        state: &str,
    ) -> Result<McpOAuthCompletion, McpOAuthError> {
        if code != "test-code" || state != "test-state" {
            return Err(McpOAuthError::InvalidState);
        }
        let pending = self
            .mcp_oauth_pending
            .lock()
            .unwrap()
            .remove(state)
            .ok_or(McpOAuthError::InvalidState)?;
        let mut servers = self.mcp_servers.lock().unwrap();
        let server = servers
            .iter_mut()
            .find(|server| server.id == pending.server_id)
            .ok_or_else(|| McpOAuthError::InvalidState)?;
        let mut connections = self.mcp_oauth_connections.lock().unwrap();
        let accounts = connections.entry((server.id, pending.user_id)).or_default();
        let is_default = accounts.is_empty();
        accounts.push(MockMcpOAuthAccount {
            id: pending.connection_id,
            label: pending.label.clone(),
            account_hint: pending.account_hint.clone(),
            is_default,
            connected_at: timestamp(),
        });
        let view = accounts
            .iter()
            .map(|account| McpOAuthConnectionView {
                id: account.id,
                label: account.label.clone(),
                account_hint: account.account_hint.clone(),
                is_default: account.is_default,
                expires_at: Some(timestamp()),
                scope: Some("read write".to_owned()),
                connected_at: Some(account.connected_at),
            })
            .collect::<Vec<_>>();
        server.oauth_connections = view;
        server.oauth_default_connection_id = accounts
            .iter()
            .find(|account| account.is_default)
            .map(|account| account.id);
        server.oauth_connected = true;
        Ok(McpOAuthCompletion {
            server_id: server.id,
            name: server.name.clone(),
            connection_id: pending.connection_id,
            connection_label: pending.label,
            connected_at: timestamp(),
        })
    }

    async fn disconnect_mcp_oauth(
        &self,
        _tenant_id: TenantId,
        user_id: UserId,
        id: McpServerId,
    ) -> Result<McpServerView, StoreError> {
        let mut servers = self.mcp_servers.lock().unwrap();
        let server = servers
            .iter_mut()
            .find(|server| server.id == id)
            .ok_or_else(|| StoreError::not_found("mcp_server", id))?;
        self.mcp_oauth_connections
            .lock()
            .unwrap()
            .remove(&(server.id, user_id));
        server.oauth_connected = false;
        server.oauth_connections.clear();
        server.oauth_default_connection_id = None;
        server.oauth_expires_at = None;
        server.oauth_scope = None;
        Ok(server.clone())
    }

    async fn set_default_mcp_oauth_account(
        &self,
        _tenant_id: TenantId,
        user_id: UserId,
        id: McpServerId,
        connection_id: Uuid,
    ) -> Result<McpServerView, StoreError> {
        let mut connections = self.mcp_oauth_connections.lock().unwrap();
        let accounts = connections
            .get_mut(&(id, user_id))
            .ok_or_else(|| StoreError::not_found("mcp_oauth_connection", connection_id))?;
        if !accounts.iter().any(|account| account.id == connection_id) {
            return Err(StoreError::not_found("mcp_oauth_connection", connection_id));
        }
        for account in accounts.iter_mut() {
            account.is_default = account.id == connection_id;
        }
        drop(connections);
        let mut servers = self.mcp_servers.lock().unwrap();
        let server = servers
            .iter_mut()
            .find(|server| server.id == id)
            .ok_or_else(|| StoreError::not_found("mcp_server", id))?;
        self.apply_mcp_accounts(server, user_id);
        Ok(server.clone())
    }

    async fn disconnect_mcp_oauth_account(
        &self,
        _tenant_id: TenantId,
        user_id: UserId,
        id: McpServerId,
        connection_id: Uuid,
    ) -> Result<McpServerView, StoreError> {
        let mut connections = self.mcp_oauth_connections.lock().unwrap();
        let accounts = connections
            .get_mut(&(id, user_id))
            .ok_or_else(|| StoreError::not_found("mcp_oauth_connection", connection_id))?;
        let position = accounts
            .iter()
            .position(|account| account.id == connection_id)
            .ok_or_else(|| StoreError::not_found("mcp_oauth_connection", connection_id))?;
        let removed = accounts.remove(position);
        if removed.is_default && !accounts.is_empty() {
            accounts[0].is_default = true;
        }
        drop(connections);
        let mut servers = self.mcp_servers.lock().unwrap();
        let server = servers
            .iter_mut()
            .find(|server| server.id == id)
            .ok_or_else(|| StoreError::not_found("mcp_server", id))?;
        self.apply_mcp_accounts(server, user_id);
        Ok(server.clone())
    }

    async fn get_github_connection(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
    ) -> Result<GitHubConnectionView, StoreError> {
        Ok(self.github_connection.lock().unwrap().clone())
    }

    async fn connect_github_connection(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        base_url: Option<&str>,
        token: &str,
    ) -> Result<GitHubConnectionView, GitHubConnectionError> {
        let token = token.trim();
        if token.is_empty() {
            return Err(GitHubConnectionError::Config(
                "GitHub token is empty".to_owned(),
            ));
        }
        if token == "invalid-token" {
            return Err(GitHubConnectionError::Unauthorized(
                "GitHub rejected the supplied token".to_owned(),
            ));
        }
        let view = GitHubConnectionView {
            connected: true,
            login: Some("mock-github-user".to_owned()),
            display_name: Some("Mock GitHub User".to_owned()),
            avatar_url: Some("https://avatars.example.invalid/mock".to_owned()),
            base_url: base_url.map(str::to_owned),
            created_at: Some(timestamp()),
            updated_at: Some(timestamp()),
        };
        *self.github_connection.lock().unwrap() = view.clone();
        Ok(view)
    }

    async fn disconnect_github_connection(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
    ) -> Result<GitHubConnectionView, StoreError> {
        let view = GitHubConnectionView::disconnected();
        *self.github_connection.lock().unwrap() = view.clone();
        Ok(view)
    }

    async fn get_gitlab_connection(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
    ) -> Result<GitLabConnectionView, StoreError> {
        Ok(self.gitlab_connection.lock().unwrap().clone())
    }

    async fn connect_gitlab_connection(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        base_url: Option<&str>,
        token: &str,
    ) -> Result<GitLabConnectionView, GitLabConnectionError> {
        let token = token.trim();
        if token.is_empty() {
            return Err(GitLabConnectionError::Config(
                "GitLab token is empty".to_owned(),
            ));
        }
        if token == "invalid-token" {
            return Err(GitLabConnectionError::Unauthorized(
                "GitLab rejected the supplied token".to_owned(),
            ));
        }
        let view = GitLabConnectionView {
            connected: true,
            login: Some("mock-gitlab-user".to_owned()),
            display_name: Some("Mock GitLab User".to_owned()),
            avatar_url: Some("https://gitlab.example.invalid/mock".to_owned()),
            base_url: base_url.map(str::to_owned),
            created_at: Some(timestamp()),
            updated_at: Some(timestamp()),
        };
        *self.gitlab_connection.lock().unwrap() = view.clone();
        Ok(view)
    }

    async fn disconnect_gitlab_connection(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
    ) -> Result<GitLabConnectionView, StoreError> {
        let view = GitLabConnectionView::disconnected();
        *self.gitlab_connection.lock().unwrap() = view.clone();
        Ok(view)
    }

    async fn list_agent_hooks(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
    ) -> Result<Vec<AgentHookView>, StoreError> {
        Ok(self.agent_hooks.lock().unwrap().clone())
    }

    async fn create_agent_hook(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        user_id: UserId,
        input: AgentHookInput,
    ) -> Result<AgentHookView, StoreError> {
        let mut hooks = self.agent_hooks.lock().unwrap();
        if hooks.iter().any(|hook| hook.name == input.name) {
            return Err(StoreError::Conflict(format!(
                "duplicate agent hook {}",
                input.name
            )));
        }
        let view = AgentHookView {
            id: Uuid::new_v4(),
            name: input.name,
            event: input.event,
            matcher: input.matcher,
            handler_type: input.handler_type,
            server_name: input.server_name,
            tool_name: input.tool_name,
            command: input.command,
            input_template: input.input_template,
            timeout_secs: input.timeout_secs,
            enabled: input.enabled,
            created_by_user_id: user_id,
            created_at: timestamp(),
            updated_at: timestamp(),
        };
        hooks.push(view.clone());
        Ok(view)
    }

    async fn update_agent_hook(
        &self,
        _tenant_id: TenantId,
        id: Uuid,
        input: AgentHookInput,
    ) -> Result<AgentHookView, StoreError> {
        let mut hooks = self.agent_hooks.lock().unwrap();
        let hook = hooks
            .iter_mut()
            .find(|hook| hook.id == id)
            .ok_or_else(|| StoreError::not_found("agent_hook", id))?;
        hook.name = input.name;
        hook.event = input.event;
        hook.matcher = input.matcher;
        hook.handler_type = input.handler_type;
        hook.server_name = input.server_name;
        hook.tool_name = input.tool_name;
        hook.command = input.command;
        hook.input_template = input.input_template;
        hook.timeout_secs = input.timeout_secs;
        hook.enabled = input.enabled;
        hook.updated_at = timestamp();
        Ok(hook.clone())
    }

    async fn delete_agent_hook(&self, _tenant_id: TenantId, id: Uuid) -> Result<(), StoreError> {
        let mut hooks = self.agent_hooks.lock().unwrap();
        let position = hooks
            .iter()
            .position(|hook| hook.id == id)
            .ok_or_else(|| StoreError::not_found("agent_hook", id))?;
        hooks.remove(position);
        Ok(())
    }

    async fn list_skills(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
    ) -> Result<Vec<SkillView>, StoreError> {
        Ok(self.skills.lock().unwrap().clone())
    }

    async fn import_skills(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        inputs: Vec<NewSkillInput>,
    ) -> Result<Vec<SkillView>, StoreError> {
        let mut skills = self.skills.lock().unwrap();
        let mut imported = Vec::new();
        for input in inputs {
            if skills.iter().any(|skill| skill.name == input.name) {
                return Err(StoreError::Conflict(format!(
                    "duplicate skill {}",
                    input.name
                )));
            }
            let view = SkillView {
                id: SkillId::new(Uuid::from_u128(0x5c_0000 + skills.len() as u128 + 1)),
                name: input.name,
                description: input.description,
                version: input.version,
                body: input.body,
                scripts: input.scripts,
                assets: input.assets,
                source_url: input.source_url,
                enabled: true,
                created_at: timestamp(),
                updated_at: timestamp(),
            };
            skills.push(view.clone());
            imported.push(view);
        }
        Ok(imported)
    }

    async fn update_skill(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        id: SkillId,
        patch: SkillPatchInput,
    ) -> Result<SkillView, StoreError> {
        let mut skills = self.skills.lock().unwrap();
        if let Some(name) = patch.name.as_deref()
            && skills
                .iter()
                .any(|skill| skill.id != id && skill.name == name)
        {
            return Err(StoreError::Conflict(format!("duplicate skill {name}")));
        }
        let skill = skills
            .iter_mut()
            .find(|skill| skill.id == id)
            .ok_or_else(|| StoreError::not_found("skill", id))?;
        if let Some(name) = patch.name {
            skill.name = name;
        }
        if let Some(description) = patch.description {
            skill.description = description;
        }
        if let Some(version) = patch.version {
            skill.version = version;
        }
        if let Some(body) = patch.body {
            skill.body = body;
        }
        if let Some(enabled) = patch.enabled {
            skill.enabled = enabled;
        }
        skill.updated_at = timestamp();
        Ok(skill.clone())
    }

    async fn delete_skill(&self, _tenant_id: TenantId, id: SkillId) -> Result<(), StoreError> {
        let mut skills = self.skills.lock().unwrap();
        let before = skills.len();
        skills.retain(|skill| skill.id != id);
        if skills.len() == before {
            return Err(StoreError::not_found("skill", id));
        }
        Ok(())
    }

    async fn get_space_settings(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
    ) -> Result<SpaceSettingsView, StoreError> {
        Ok(self.space_settings.lock().unwrap().clone())
    }

    async fn get_space_ip_allowlist(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
    ) -> Result<Vec<String>, StoreError> {
        Ok(self.space_settings.lock().unwrap().allowed_ip_cidrs.clone())
    }

    async fn update_space_settings(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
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
        let previous = self.space_settings.lock().unwrap().clone();
        let allowed_models = allowed_models.unwrap_or(previous.allowed_models);
        let default_model = match default_model {
            Some(value) => value,
            None => previous.default_model,
        };
        if let Some(model) = default_model.as_deref()
            && !allowed_models.is_empty()
            && !allowed_models.iter().any(|entry| {
                entry == model
                    || lanting_provider::upstream_model_id(entry)
                        == lanting_provider::upstream_model_id(model)
            })
        {
            return Err(StoreError::Conflict(format!(
                "default_model_not_allowed: default model {model} is not allowed in this space"
            )));
        }
        let legal_hold_next = legal_hold.unwrap_or(previous.legal_hold);
        let legal_hold_reason_next = match legal_hold {
            Some(true) => legal_hold_reason
                .unwrap_or(&previous.legal_hold_reason)
                .to_owned(),
            Some(false) => String::new(),
            None => previous.legal_hold_reason.clone(),
        };
        let legal_hold_changed = legal_hold_next != previous.legal_hold
            || (legal_hold_next && legal_hold_reason_next != previous.legal_hold_reason);
        let view = SpaceSettingsView {
            allowed_models,
            allowed_ip_cidrs: allowed_ip_cidrs.unwrap_or(previous.allowed_ip_cidrs),
            agent_store_browsing_enabled: previous.agent_store_browsing_enabled,
            agent_store_publishing_enabled: previous.agent_store_publishing_enabled,
            default_model,
            embedding_model: previous.embedding_model.clone(),
            speech_model: previous.speech_model.clone(),
            transcription_model: previous.transcription_model.clone(),
            workspace_instructions: workspace_instructions
                .map(str::to_owned)
                .unwrap_or(previous.workspace_instructions),
            retention_days: match retention_days {
                Some(value) => value,
                None => previous.retention_days,
            },
            run_quota_per_day: match run_quota_per_day {
                Some(value) => value,
                None => previous.run_quota_per_day,
            },
            member_run_quota_per_day: match member_run_quota_per_day {
                Some(value) => value,
                None => previous.member_run_quota_per_day,
            },
            legal_hold: legal_hold_next,
            legal_hold_reason: legal_hold_reason_next,
            legal_hold_updated_at: if legal_hold_changed {
                Some(timestamp())
            } else {
                previous.legal_hold_updated_at
            },
            updated_at: timestamp(),
        };
        *self.space_settings.lock().unwrap() = view.clone();
        Ok(view)
    }

    async fn update_agent_store_policy(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        browsing_enabled: Option<bool>,
        publishing_enabled: Option<bool>,
    ) -> Result<SpaceSettingsView, StoreError> {
        let mut settings = self.space_settings.lock().unwrap();
        settings.agent_store_browsing_enabled =
            browsing_enabled.unwrap_or(settings.agent_store_browsing_enabled);
        settings.agent_store_publishing_enabled =
            publishing_enabled.unwrap_or(settings.agent_store_publishing_enabled);
        settings.updated_at = timestamp();
        Ok(settings.clone())
    }

    async fn list_workspace_domains(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
    ) -> Result<Vec<WorkspaceDomainView>, StoreError> {
        Ok(self.workspace_domains.lock().unwrap().clone())
    }

    async fn create_workspace_domain(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _created_by_user_id: UserId,
        domain: &str,
        auto_join_role: Role,
    ) -> Result<WorkspaceDomainView, StoreError> {
        let mut domains = self.workspace_domains.lock().unwrap();
        if domains.iter().any(|item| item.domain == domain) {
            return Err(StoreError::Conflict(
                "domain is already configured in this tenant".to_owned(),
            ));
        }
        let token = crate::builder_profile::new_verification_token();
        let view = WorkspaceDomainView {
            id: Uuid::new_v4(),
            domain: domain.to_owned(),
            auto_join_role,
            verified: false,
            verification_token: Some(token.clone()),
            verification_record: Some(crate::builder_profile::verification_record(domain)),
            verification_value: Some(crate::builder_profile::verification_value(&token)),
            verified_at: None,
            created_at: timestamp(),
            updated_at: timestamp(),
        };
        domains.push(view.clone());
        Ok(view)
    }

    async fn get_workspace_domain(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        id: Uuid,
    ) -> Result<WorkspaceDomainView, StoreError> {
        self.workspace_domains
            .lock()
            .unwrap()
            .iter()
            .find(|item| item.id == id)
            .cloned()
            .ok_or_else(|| StoreError::not_found("workspace domain", id))
    }

    async fn mark_workspace_domain_verified(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        id: Uuid,
        token: &str,
    ) -> Result<WorkspaceDomainView, StoreError> {
        let mut domains = self.workspace_domains.lock().unwrap();
        let domain = domains
            .iter_mut()
            .find(|item| item.id == id)
            .ok_or_else(|| StoreError::not_found("workspace domain", id))?;
        if domain.verified {
            return Ok(domain.clone());
        }
        if domain.verification_token.as_deref() != Some(token) {
            return Err(StoreError::Conflict(
                "workspace domain verification token does not match".to_owned(),
            ));
        }
        domain.verified = true;
        domain.verification_token = None;
        domain.verification_record = None;
        domain.verification_value = None;
        domain.verified_at = Some(timestamp());
        domain.updated_at = timestamp();
        Ok(domain.clone())
    }

    async fn delete_workspace_domain(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        id: Uuid,
    ) -> Result<(), StoreError> {
        let mut domains = self.workspace_domains.lock().unwrap();
        let before = domains.len();
        domains.retain(|item| item.id != id);
        if domains.len() == before {
            return Err(StoreError::not_found("workspace domain", id));
        }
        Ok(())
    }

    async fn get_audit_webhook(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
    ) -> Result<AuditWebhookView, StoreError> {
        let mut view = self.audit_webhook.lock().unwrap().clone();
        view.secret = None;
        Ok(view)
    }

    async fn update_audit_webhook(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _created_by_user_id: UserId,
        enabled: bool,
        endpoint: &str,
    ) -> Result<AuditWebhookView, StoreError> {
        let mut view = self.audit_webhook.lock().unwrap();
        let created_secret = if !view.configured {
            let secret = crate::state::new_audit_webhook_secret();
            *self.audit_webhook_secret.lock().unwrap() = secret.clone();
            Some(secret)
        } else {
            None
        };
        view.configured = true;
        view.enabled = enabled;
        view.endpoint = Some(endpoint.to_owned());
        view.secret_configured = true;
        view.secret = None;
        view.updated_at = Some(timestamp());
        let mut response = view.clone();
        response.secret = created_secret;
        Ok(response)
    }

    async fn rotate_audit_webhook_secret(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
    ) -> Result<AuditWebhookView, StoreError> {
        let mut view = self.audit_webhook.lock().unwrap();
        if !view.configured {
            return Err(StoreError::Conflict(
                "configure the audit webhook before rotating its secret".to_owned(),
            ));
        }
        let secret = crate::state::new_audit_webhook_secret();
        *self.audit_webhook_secret.lock().unwrap() = secret.clone();
        view.secret = None;
        view.updated_at = Some(timestamp());
        let mut response = view.clone();
        response.secret = Some(secret);
        Ok(response)
    }

    async fn record_audit(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        user_id: UserId,
        action: &str,
    ) -> Result<(), StoreError> {
        let mut events = self.audit_events.lock().unwrap();
        let id = events.len() as i64 + 1;
        events.push(AuditEventView {
            id,
            user_id: Some(user_id),
            action: action.to_owned(),
            resource: String::new(),
            metadata: json!({}),
            created_at: timestamp(),
        });
        Ok(())
    }

    async fn cancel_descendants(
        &self,
        _tenant_id: TenantId,
        _run_id: RunId,
    ) -> Result<Vec<RunId>, StoreError> {
        Ok(Vec::new())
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
        let token = format!("lanting_test_{}", Uuid::new_v4().simple());
        let view = PatView {
            id: Uuid::new_v4(),
            name: name.to_owned(),
            scopes,
            created_at: timestamp(),
            revoked_at: None,
            token: Some(token.clone()),
        };
        self.pats.lock().unwrap().push((view.clone(), token));
        let _ = (tenant_id, space_id, user_id, role);
        Ok(view)
    }

    async fn list_pats(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
    ) -> Result<Vec<PatView>, StoreError> {
        Ok(self
            .pats
            .lock()
            .unwrap()
            .iter()
            .map(|(view, _)| {
                let mut view = view.clone();
                view.token = None;
                view
            })
            .collect())
    }

    async fn revoke_pat(&self, _tenant_id: TenantId, id: Uuid) -> Result<(), StoreError> {
        let mut pats = self.pats.lock().unwrap();
        let Some((view, _)) = pats.iter_mut().find(|(view, _)| view.id == id) else {
            return Err(StoreError::not_found("pat", id));
        };
        view.revoked_at = Some(timestamp());
        Ok(())
    }

    async fn list_service_accounts(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
    ) -> Result<Vec<ServiceAccountView>, StoreError> {
        Ok(self.service_accounts.lock().unwrap().clone())
    }

    async fn get_service_account(
        &self,
        _tenant_id: TenantId,
        id: Uuid,
    ) -> Result<ServiceAccountView, StoreError> {
        self.service_accounts
            .lock()
            .unwrap()
            .iter()
            .find(|account| account.id == id)
            .cloned()
            .ok_or_else(|| StoreError::not_found("service_account", id))
    }

    async fn create_service_account(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        created_by_user_id: UserId,
        name: &str,
        role: lanting_authz::Role,
    ) -> Result<ServiceAccountView, StoreError> {
        let mut accounts = self.service_accounts.lock().unwrap();
        if accounts
            .iter()
            .any(|account| account.name.eq_ignore_ascii_case(name))
        {
            return Err(StoreError::Conflict(format!(
                "duplicate service account {name}"
            )));
        }
        let view = ServiceAccountView {
            id: Uuid::new_v4(),
            name: name.to_owned(),
            role,
            enabled: true,
            created_by_user_id: Some(created_by_user_id),
            created_at: timestamp(),
            updated_at: timestamp(),
        };
        accounts.push(view.clone());
        Ok(view)
    }

    async fn set_service_account_enabled(
        &self,
        _tenant_id: TenantId,
        id: Uuid,
        enabled: bool,
    ) -> Result<ServiceAccountView, StoreError> {
        let mut accounts = self.service_accounts.lock().unwrap();
        let account = accounts
            .iter_mut()
            .find(|account| account.id == id)
            .ok_or_else(|| StoreError::not_found("service_account", id))?;
        account.enabled = enabled;
        account.updated_at = timestamp();
        let view = account.clone();
        if !enabled {
            let mut tokens = self.service_account_tokens.lock().unwrap();
            if let Some(tokens) = tokens.get_mut(&id) {
                for (token, _) in tokens {
                    token.revoked_at.get_or_insert(timestamp());
                }
            }
        }
        Ok(view)
    }

    async fn delete_service_account(
        &self,
        _tenant_id: TenantId,
        id: Uuid,
    ) -> Result<(), StoreError> {
        let mut accounts = self.service_accounts.lock().unwrap();
        let position = accounts
            .iter()
            .position(|account| account.id == id)
            .ok_or_else(|| StoreError::not_found("service_account", id))?;
        accounts.remove(position);
        self.service_account_tokens.lock().unwrap().remove(&id);
        Ok(())
    }

    async fn list_service_account_tokens(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        service_account_id: Uuid,
    ) -> Result<Vec<ServiceAccountTokenView>, StoreError> {
        if !self
            .service_accounts
            .lock()
            .unwrap()
            .iter()
            .any(|account| account.id == service_account_id)
        {
            return Err(StoreError::not_found("service_account", service_account_id));
        }
        Ok(self
            .service_account_tokens
            .lock()
            .unwrap()
            .get(&service_account_id)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|(mut view, _)| {
                view.token = None;
                view
            })
            .collect())
    }

    async fn create_service_account_token(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        created_by_user_id: UserId,
        service_account_id: Uuid,
        name: &str,
        scopes: Vec<String>,
        expires_at: DateTime<Utc>,
    ) -> Result<ServiceAccountTokenView, StoreError> {
        let accounts = self.service_accounts.lock().unwrap();
        let account = accounts
            .iter()
            .find(|account| account.id == service_account_id)
            .ok_or_else(|| StoreError::not_found("service_account", service_account_id))?;
        if !account.enabled {
            return Err(StoreError::Conflict(
                "service account is disabled".to_owned(),
            ));
        }
        let token = format!(
            "{}{}",
            lanting_auth::SERVICE_ACCOUNT_TOKEN_PREFIX,
            Uuid::new_v4().simple()
        );
        let view = ServiceAccountTokenView {
            id: Uuid::new_v4(),
            service_account_id,
            name: name.to_owned(),
            scopes,
            expires_at,
            created_by_user_id: Some(created_by_user_id),
            created_at: timestamp(),
            revoked_at: None,
            token: Some(token.clone()),
        };
        self.service_account_tokens
            .lock()
            .unwrap()
            .entry(service_account_id)
            .or_default()
            .push((view.clone(), token));
        Ok(view)
    }

    async fn revoke_service_account_token(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        service_account_id: Uuid,
        token_id: Uuid,
    ) -> Result<ServiceAccountTokenView, StoreError> {
        let mut tokens = self.service_account_tokens.lock().unwrap();
        let Some((view, _)) = tokens
            .get_mut(&service_account_id)
            .and_then(|tokens| tokens.iter_mut().find(|(view, _)| view.id == token_id))
        else {
            return Err(StoreError::not_found("service_account_token", token_id));
        };
        view.revoked_at = Some(view.revoked_at.unwrap_or_else(timestamp));
        Ok(view.clone())
    }

    async fn authenticate_pat(
        &self,
        token: &str,
    ) -> Result<Option<lanting_auth::Principal>, StoreError> {
        let pats = self.pats.lock().unwrap();
        Ok(pats
            .iter()
            .find(|(view, plaintext)| plaintext == token && view.revoked_at.is_none())
            .map(|_| lanting_auth::Principal {
                tenant_id: tenant_id(),
                space_id: space_id(),
                user_id: UserId::new(Uuid::from_u128(0x0e)),
                role: Role::Owner,
            }))
    }

    async fn authenticate_scim_token(
        &self,
        token: &str,
    ) -> Result<Option<ScimTokenAuth>, StoreError> {
        let pats = self.pats.lock().unwrap();
        let Some((view, _)) = pats
            .iter()
            .find(|(view, plaintext)| plaintext == token && view.revoked_at.is_none())
        else {
            return Ok(None);
        };
        if !view.scopes.iter().any(|scope| scope == "scim") {
            return Ok(Some(ScimTokenAuth::InsufficientScope));
        }
        Ok(Some(ScimTokenAuth::Authorized(lanting_auth::Principal {
            tenant_id: tenant_id(),
            space_id: space_id(),
            user_id: UserId::new(Uuid::from_u128(0x0e)),
            role: Role::Owner,
        })))
    }

    async fn list_scim_users(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
    ) -> Result<Vec<ScimUserView>, StoreError> {
        Ok(self.scim_snapshot())
    }

    async fn get_scim_user(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        user_id: UserId,
    ) -> Result<ScimUserView, StoreError> {
        self.scim_snapshot()
            .into_iter()
            .find(|user| user.user_id == user_id)
            .ok_or_else(|| StoreError::not_found("scim user", user_id))
    }

    async fn create_scim_user(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        external_id: Option<&str>,
        user_name: &str,
        display_name: &str,
        active: bool,
    ) -> Result<ScimUserView, StoreError> {
        if self
            .scim_snapshot()
            .iter()
            .any(|user| user.user_name.eq_ignore_ascii_case(user_name))
        {
            return Err(StoreError::Conflict(
                "a user with this userName already exists".to_owned(),
            ));
        }
        let user = ScimUserView {
            user_id: UserId::new(Uuid::new_v4()),
            external_id: external_id.map(str::to_owned),
            user_name: user_name.to_ascii_lowercase(),
            display_name: display_name.to_owned(),
            role: Role::Member,
            active,
            created_at: timestamp(),
            updated_at: timestamp(),
        };
        self.scim_users.lock().unwrap().push(user.clone());
        if active {
            self.members.lock().unwrap().push(MemberView {
                user_id: user.user_id,
                email: user.user_name.clone(),
                display_name: user.display_name.clone(),
                role: user.role,
                created_at: user.created_at,
            });
        }
        Ok(user)
    }

    async fn update_scim_user(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        user_id: UserId,
        update: ScimUserUpdate,
    ) -> Result<ScimUserView, StoreError> {
        let mut user = self
            .scim_snapshot()
            .into_iter()
            .find(|user| user.user_id == user_id)
            .ok_or_else(|| StoreError::not_found("scim user", user_id))?;
        if let Some(external_id) = update.external_id {
            user.external_id = external_id;
        }
        if let Some(user_name) = update.user_name {
            user.user_name = user_name.to_ascii_lowercase();
        }
        if let Some(display_name) = update.display_name {
            user.display_name = display_name;
        }
        if let Some(active) = update.active {
            user.active = active;
        }
        user.updated_at = timestamp();

        let mut members = self.members.lock().unwrap();
        members.retain(|member| member.user_id != user_id || user.active);
        if user.active {
            if let Some(member) = members.iter_mut().find(|member| member.user_id == user_id) {
                member.email = user.user_name.clone();
                member.display_name = user.display_name.clone();
                member.role = user.role;
            } else {
                members.push(MemberView {
                    user_id,
                    email: user.user_name.clone(),
                    display_name: user.display_name.clone(),
                    role: user.role,
                    created_at: user.created_at,
                });
            }
        }
        drop(members);

        let mut stored = self.scim_users.lock().unwrap();
        if let Some(existing) = stored.iter_mut().find(|item| item.user_id == user_id) {
            *existing = user.clone();
        } else {
            stored.push(user.clone());
        }
        Ok(user)
    }

    async fn me(
        &self,
        identity: &lanting_auth::AuthenticatedIdentity,
    ) -> Result<MeView, StoreError> {
        Ok(MeView {
            user_id: identity.user_id,
            email: identity
                .email
                .clone()
                .unwrap_or_else(|| "owner@example.invalid".to_owned()),
            display_name: self
                .display_name
                .lock()
                .unwrap()
                .clone()
                .or_else(|| identity.display_name.clone())
                .unwrap_or_else(|| "Owner".to_owned()),
            tenant_id: identity.tenant_id,
            memberships: self.spaces.lock().unwrap().clone(),
            preferences: self.preferences.lock().unwrap().clone(),
            must_change_password: false,
            setup_completed: true,
        })
    }

    async fn update_me(
        &self,
        identity: &lanting_auth::AuthenticatedIdentity,
        display_name: Option<&str>,
        preferences: Option<Value>,
    ) -> Result<MeView, StoreError> {
        if let Some(name) = display_name {
            *self.display_name.lock().unwrap() = Some(name.to_owned());
        }
        if let Some(preferences) = preferences {
            *self.preferences.lock().unwrap() = preferences;
        }
        self.me(identity).await
    }

    async fn get_builder_profile(
        &self,
        _tenant_id: TenantId,
        _user_id: UserId,
    ) -> Result<BuilderProfileView, StoreError> {
        Ok(self.builder_profile.lock().unwrap().clone())
    }

    async fn update_builder_profile(
        &self,
        _tenant_id: TenantId,
        _user_id: UserId,
        display_name: &str,
        website_url: Option<&str>,
        domain: Option<&str>,
    ) -> Result<BuilderProfileView, StoreError> {
        let mut profile = self.builder_profile.lock().unwrap();
        let same_domain = domain.is_some() && profile.domain.as_deref() == domain;
        let verified_at = same_domain.then_some(profile.verified_at).flatten();
        let token = if domain.is_none() || verified_at.is_some() {
            None
        } else if same_domain {
            profile
                .verification_token
                .clone()
                .or_else(|| Some(crate::builder_profile::new_verification_token()))
        } else {
            domain.map(|_| crate::builder_profile::new_verification_token())
        };
        profile.display_name = display_name.to_owned();
        profile.website_url = website_url.map(str::to_owned);
        profile.domain = domain.map(str::to_owned);
        profile.domain_verified = verified_at.is_some();
        profile.verification_token = token.clone();
        profile.verification_record = profile
            .domain
            .as_deref()
            .map(crate::builder_profile::verification_record);
        profile.verification_value = token
            .as_deref()
            .map(crate::builder_profile::verification_value);
        profile.verified_at = verified_at;
        profile.updated_at = Some(timestamp());
        Ok(profile.clone())
    }

    async fn mark_builder_domain_verified(
        &self,
        _tenant_id: TenantId,
        _user_id: UserId,
        token: &str,
    ) -> Result<BuilderProfileView, StoreError> {
        let mut profile = self.builder_profile.lock().unwrap();
        if profile.domain_verified {
            return Ok(profile.clone());
        }
        if profile.verification_token.as_deref() != Some(token) {
            return Err(StoreError::Conflict(
                "builder verification token does not match".to_owned(),
            ));
        }
        profile.domain_verified = true;
        profile.verification_token = None;
        profile.verification_value = None;
        profile.verified_at = Some(timestamp());
        profile.updated_at = Some(timestamp());
        Ok(profile.clone())
    }

    async fn get_my_public_profile(
        &self,
        _tenant_id: TenantId,
        user_id: UserId,
    ) -> Result<MyPublicProfileView, StoreError> {
        Ok(self.my_public_profile(user_id))
    }

    async fn update_my_public_profile(
        &self,
        _tenant_id: TenantId,
        user_id: UserId,
        slug: &str,
        bio: &str,
        is_public: bool,
    ) -> Result<MyPublicProfileView, StoreError> {
        let mut profile = self.public_profile.lock().unwrap();
        profile.slug = Some(slug.to_owned());
        profile.bio = bio.to_owned();
        profile.is_public = is_public;
        profile.updated_at = Some(timestamp());
        drop(profile);
        Ok(self.my_public_profile(user_id))
    }

    async fn add_my_public_profile_site(
        &self,
        _tenant_id: TenantId,
        user_id: UserId,
        site_id: Uuid,
    ) -> Result<MyPublicProfileView, StoreError> {
        let owns_site = self
            .sites
            .lock()
            .unwrap()
            .iter()
            .any(|site| site.view.id == site_id && site.owner_id == Some(user_id));
        if !owns_site {
            return Err(StoreError::not_found("site", site_id));
        }
        let mut profile = self.public_profile.lock().unwrap();
        if profile.slug.is_none() {
            return Err(StoreError::Conflict(
                "save the public profile before selecting Sites".to_owned(),
            ));
        }
        if !profile.site_ids.contains(&site_id) {
            profile.site_ids.push(site_id);
        }
        profile.updated_at = Some(timestamp());
        drop(profile);
        Ok(self.my_public_profile(user_id))
    }

    async fn remove_my_public_profile_site(
        &self,
        _tenant_id: TenantId,
        user_id: UserId,
        site_id: Uuid,
    ) -> Result<MyPublicProfileView, StoreError> {
        let mut profile = self.public_profile.lock().unwrap();
        profile.site_ids.retain(|id| *id != site_id);
        profile.updated_at = Some(timestamp());
        drop(profile);
        Ok(self.my_public_profile(user_id))
    }

    async fn public_profile(&self, slug: &str) -> Result<Option<PublicProfileView>, StoreError> {
        let profile = self.public_profile.lock().unwrap().clone();
        if !profile.is_public || profile.slug.as_deref() != Some(slug) {
            return Ok(None);
        }
        let view = self.my_public_profile(UserId::new(Uuid::from_u128(0x01)));
        Ok(Some(PublicProfileView {
            display_name: view.display_name,
            slug: slug.to_owned(),
            bio: profile.bio,
            sites: view.sites,
            updated_at: profile.updated_at.unwrap_or_else(timestamp),
        }))
    }

    async fn export_my_data(
        &self,
        _tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
    ) -> Result<Value, StoreError> {
        let drafts = self
            .drafts
            .lock()
            .unwrap()
            .iter()
            .filter(|((_, owner), _)| *owner == user_id)
            .map(|((session_id, _), (text, updated_at))| {
                json!({
                    "session_id": session_id,
                    "text": text,
                    "updated_at": updated_at,
                })
            })
            .collect::<Vec<_>>();
        let public_profile = self.my_public_profile(user_id);
        let github_connection = self.github_connection.lock().unwrap().clone();
        Ok(json!({
            "exported_at": timestamp(),
            "user": {
                "user_id": user_id,
                "email": "member@example.invalid",
                "display_name": self.display_name.lock().unwrap().clone().unwrap_or_else(|| "Member".to_owned()),
                "preferences": self.preferences.lock().unwrap().clone(),
            },
            "space_id": space_id,
            "sessions": self.sessions.lock().unwrap().iter().map(|session| json!({
                "session": session,
                "messages": self.messages.lock().unwrap().iter().filter(|message| message.session_id == session.id).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "memories": self.memories.lock().unwrap().clone(),
            "files": self.user_files.lock().unwrap().clone(),
            "drafts": drafts,
            "public_profile": public_profile,
            "github_connection": github_connection,
        }))
    }

    async fn preview_workspace_import(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        input: &WorkspaceImportInput,
    ) -> Result<WorkspaceImportPreview, StoreError> {
        let existing = crate::state::ImportExisting {
            custom_instructions: self
                .preferences
                .lock()
                .unwrap()
                .get("custom_instructions")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_owned(),
            projects: self
                .projects
                .lock()
                .unwrap()
                .iter()
                .map(|project| (project.name.to_ascii_lowercase(), project.id))
                .collect(),
            sessions: self
                .sessions
                .lock()
                .unwrap()
                .iter()
                .map(|session| session.title.trim().to_ascii_lowercase())
                .collect(),
            memories: self
                .memories
                .lock()
                .unwrap()
                .iter()
                .map(|memory| memory.content.trim().to_owned())
                .collect(),
            prompts: self
                .prompts
                .lock()
                .unwrap()
                .iter()
                .map(|prompt| prompt.title.trim().to_ascii_lowercase())
                .collect(),
            skills: self
                .skills
                .lock()
                .unwrap()
                .iter()
                .map(|skill| skill.name.trim().to_ascii_lowercase())
                .collect(),
            mcp_servers: self
                .mcp_servers
                .lock()
                .unwrap()
                .iter()
                .map(|server| server.name.trim().to_ascii_lowercase())
                .collect(),
            hooks: self
                .agent_hooks
                .lock()
                .unwrap()
                .iter()
                .map(|hook| hook.name.trim().to_ascii_lowercase())
                .collect(),
            agents: self
                .agents
                .lock()
                .unwrap()
                .iter()
                .map(|agent| agent.name.trim().to_ascii_lowercase())
                .collect(),
        };
        Ok(crate::state::import_preview_from_existing(input, &existing))
    }

    async fn import_workspace(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        input: WorkspaceImportInput,
    ) -> Result<WorkspaceImportResult, StoreError> {
        let preview = self
            .preview_workspace_import(tenant_id, space_id, user_id, &input)
            .await?;
        let mut imported = ImportCounts::default();
        let mut skipped = ImportCounts::default();
        let mut warnings = preview.warnings;
        let bundle = input.payload;

        let instructions = bundle.custom_instructions.trim();
        if !instructions.is_empty() {
            let existing = self
                .preferences
                .lock()
                .unwrap()
                .get("custom_instructions")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_owned();
            if existing.contains(instructions) {
                skipped.custom_instructions = 1;
            } else {
                let mut merged = if existing.is_empty() {
                    instructions.to_owned()
                } else {
                    format!("{existing}\n\n{instructions}")
                };
                if merged.chars().count() > 4_000 {
                    merged = merged.chars().take(4_000).collect();
                    warnings.push(
                        "custom instructions exceeded 4000 characters and were truncated"
                            .to_owned(),
                    );
                }
                let mut preferences = self.preferences.lock().unwrap();
                if !preferences.is_object() {
                    *preferences = json!({});
                }
                preferences["custom_instructions"] = json!(merged);
                imported.custom_instructions = 1;
            }
        }

        let mut project_ids: HashMap<String, ProjectId> = self
            .projects
            .lock()
            .unwrap()
            .iter()
            .map(|project| (project.name.to_ascii_lowercase(), project.id))
            .collect();
        let mut created_project_ids = Vec::new();
        for project in bundle.projects {
            let key = project.name.trim().to_ascii_lowercase();
            if project_ids.contains_key(&key) {
                skipped.projects += 1;
                continue;
            }
            let created = self
                .create_project(
                    tenant_id,
                    space_id,
                    NewProjectInput {
                        name: project.name.trim().to_owned(),
                        instructions: project.instructions.trim().to_owned(),
                        default_model: project.default_model,
                        repository_url: None,
                        visibility: "space".to_owned(),
                    },
                )
                .await?;
            project_ids.insert(key, created.id);
            created_project_ids.push(created.id);
            imported.projects += 1;
        }

        let mut session_titles: HashSet<String> = self
            .sessions
            .lock()
            .unwrap()
            .iter()
            .map(|session| session.title.trim().to_ascii_lowercase())
            .collect();
        let mut session_ids = Vec::new();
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
            let session = self
                .create_session(
                    tenant_id,
                    space_id,
                    CreateSessionInput {
                        title,
                        project_id,
                        temporary: false,
                        group_chat: false,
                        participant_user_ids: &[],
                        created_by_user_id: user_id,
                    },
                )
                .await?;
            session_titles.insert(key);
            imported.chats += 1;
            for message in chat.messages {
                let role = match message.role {
                    ImportMessageRole::User => lanting_types::Role::User,
                    ImportMessageRole::Assistant => lanting_types::Role::Assistant,
                };
                self.messages.lock().unwrap().push(Message {
                    id: MessageId::new(Uuid::new_v4()),
                    session_id: session.id,
                    role,
                    parts: vec![Part::Text {
                        text: message.content.trim().to_owned(),
                    }],
                    run_id: None,
                    created_at: timestamp(),
                });
                imported.messages += 1;
            }
            session_ids.push(session.id);
        }

        let mut memory_contents: HashSet<String> = self
            .memories
            .lock()
            .unwrap()
            .iter()
            .map(|memory| memory.content.trim().to_owned())
            .collect();
        for memory in bundle.memories {
            let content = memory.content.trim();
            if memory_contents.contains(content) {
                skipped.memories += 1;
                continue;
            }
            self.create_memory(
                tenant_id,
                space_id,
                user_id,
                NewMemoryInput {
                    scope: lanting_store::MemoryScope::User,
                    content: content.to_owned(),
                    pinned: memory.pinned,
                    project_id: None,
                },
            )
            .await?;
            memory_contents.insert(content.to_owned());
            imported.memories += 1;
        }

        let mut prompt_titles: HashSet<String> = self
            .prompts
            .lock()
            .unwrap()
            .iter()
            .map(|prompt| prompt.title.trim().to_ascii_lowercase())
            .collect();
        for prompt in bundle.prompts {
            let title = prompt.title.trim();
            let key = title.to_ascii_lowercase();
            if prompt_titles.contains(&key) {
                skipped.prompts += 1;
                continue;
            }
            self.create_prompt(tenant_id, space_id, user_id, title, prompt.body.trim())
                .await?;
            prompt_titles.insert(key);
            imported.prompts += 1;
        }

        let mut skill_names: HashSet<String> = self
            .skills
            .lock()
            .unwrap()
            .iter()
            .map(|skill| skill.name.trim().to_ascii_lowercase())
            .collect();
        let mut new_skills = Vec::new();
        for skill in bundle.skills {
            let key = skill.name.trim().to_ascii_lowercase();
            if skill_names.contains(&key) {
                skipped.skills += 1;
                continue;
            }
            skill_names.insert(key);
            new_skills.push(NewSkillInput {
                name: skill.name.trim().to_owned(),
                description: skill.description.trim().to_owned(),
                version: skill.version.trim().to_owned(),
                body: skill.body.trim().to_owned(),
                scripts: Vec::new(),
                assets: Vec::new(),
                source_url: None,
            });
        }
        if !new_skills.is_empty() {
            imported.skills = self
                .import_skills(tenant_id, space_id, new_skills)
                .await?
                .len();
        }

        let mut mcp_names: HashSet<String> = self
            .mcp_servers
            .lock()
            .unwrap()
            .iter()
            .map(|server| server.name.trim().to_ascii_lowercase())
            .collect();
        for server in bundle.mcp_servers {
            let key = server.name.trim().to_ascii_lowercase();
            if mcp_names.contains(&key) {
                skipped.mcp_servers += 1;
                continue;
            }
            self.create_mcp_server(
                tenant_id,
                space_id,
                NewMcpServerInput {
                    name: server.name.trim().to_owned(),
                    transport: server.transport.trim().to_ascii_lowercase(),
                    endpoint: server.endpoint,
                    command: server.command,
                    args: json!(server.args),
                    bearer: None,
                    oauth_enabled: false,
                    oauth_client_id: None,
                    allowed_tools: server.allowed_tools,
                    approval_policy: server.approval_policy.trim().to_owned(),
                    enabled: true,
                },
            )
            .await?;
            mcp_names.insert(key);
            imported.mcp_servers += 1;
        }

        let mut hook_names: HashSet<String> = self
            .agent_hooks
            .lock()
            .unwrap()
            .iter()
            .map(|hook| hook.name.trim().to_ascii_lowercase())
            .collect();
        for hook in bundle.hooks {
            let key = hook.name.trim().to_ascii_lowercase();
            if hook_names.contains(&key) {
                skipped.hooks += 1;
                continue;
            }
            let handler_type = if hook.handler_type.trim().is_empty() {
                if hook.server_name.is_some() && hook.tool_name.is_some() {
                    "mcp_tool".to_owned()
                } else {
                    "command".to_owned()
                }
            } else {
                hook.handler_type.trim().to_ascii_lowercase()
            };
            self.create_agent_hook(
                tenant_id,
                space_id,
                user_id,
                AgentHookInput {
                    name: hook.name.trim().to_owned(),
                    event: hook.event.trim().to_owned(),
                    matcher: hook.matcher.trim().to_owned(),
                    handler_type,
                    server_name: hook.server_name,
                    tool_name: hook.tool_name,
                    command: hook.command,
                    input_template: if hook.input_template.is_object() {
                        hook.input_template
                    } else {
                        json!({})
                    },
                    timeout_secs: hook.timeout_secs,
                    enabled: hook.enabled,
                },
            )
            .await?;
            hook_names.insert(key);
            imported.hooks += 1;
        }

        let mut agent_names: HashSet<String> = self
            .agents
            .lock()
            .unwrap()
            .iter()
            .map(|agent| agent.name.trim().to_ascii_lowercase())
            .collect();
        let mut agent_ids = Vec::new();
        for agent in bundle.agents {
            let key = agent.name.trim().to_ascii_lowercase();
            if agent_names.contains(&key) {
                skipped.agents += 1;
                continue;
            }
            let created = self
                .create_agent(
                    tenant_id,
                    space_id,
                    user_id,
                    NewAgentInput {
                        role: String::new(),
                        name: agent.name.trim().to_owned(),
                        description: agent.description.trim().to_owned(),
                        system_prompt: agent.system_prompt.trim().to_owned(),
                        model: agent.model.trim().to_owned(),
                        tools: agent.tools,
                        skills: agent.skills,
                        mcp_server_ids: Vec::new(),
                        budget: agent.budget,
                        conversation_starters: agent.conversation_starters,
                        knowledge_collection_ids: Vec::new(),
                        actions: Vec::new(),
                        visibility: "team".to_owned(),
                    },
                )
                .await?;
            agent_names.insert(key);
            agent_ids.push(created.id);
            imported.agents += 1;
        }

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
        _tenant_id: TenantId,
        _user_id: UserId,
    ) -> Result<(), StoreError> {
        self.ensure_deletions_allowed()?;
        Ok(())
    }

    async fn list_spaces(
        &self,
        _tenant_id: TenantId,
        _user_id: UserId,
    ) -> Result<Vec<MembershipView>, StoreError> {
        Ok(self.spaces.lock().unwrap().clone())
    }

    async fn create_space(
        &self,
        _tenant_id: TenantId,
        _user_id: UserId,
        input: CreateSpaceInput,
    ) -> Result<MembershipView, StoreError> {
        let view = MembershipView {
            space_id: SpaceId::new(Uuid::new_v4()),
            space_name: input.name,
            space_description: input.description,
            parent_space_id: input.parent_space_id,
            inherit_from_parent: input.inherit_from_parent,
            role: Role::Owner,
            created_at: timestamp(),
        };
        self.spaces.lock().unwrap().push(view.clone());
        Ok(view)
    }

    async fn update_space(
        &self,
        _tenant_id: TenantId,
        id: SpaceId,
        input: UpdateSpaceInput,
    ) -> Result<SpaceView, StoreError> {
        let mut spaces = self.spaces.lock().unwrap();
        let space = spaces
            .iter_mut()
            .find(|space| space.space_id == id)
            .ok_or_else(|| StoreError::not_found("space", id))?;
        space.space_name = input.name.clone();
        if let Some(description) = input.description {
            space.space_description = description;
        }
        if let Some(parent) = input.parent_space_id {
            space.parent_space_id = parent;
        }
        if let Some(inherit) = input.inherit_from_parent {
            space.inherit_from_parent = inherit;
        }
        Ok(SpaceView {
            id,
            name: input.name,
            description: space.space_description.clone(),
            parent_space_id: space.parent_space_id,
            inherit_from_parent: space.inherit_from_parent,
            created_at: space.created_at,
        })
    }

    async fn delete_space(&self, _tenant_id: TenantId, id: SpaceId) -> Result<(), StoreError> {
        self.ensure_deletions_allowed()?;
        let mut spaces = self.spaces.lock().unwrap();
        let before = spaces.len();
        spaces.retain(|space| space.space_id != id);
        if spaces.len() == before {
            return Err(StoreError::not_found("space", id));
        }
        Ok(())
    }

    async fn list_members(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
    ) -> Result<Vec<MemberView>, StoreError> {
        Ok(self.members.lock().unwrap().clone())
    }

    async fn update_member_role(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        user_id: UserId,
        role: Role,
    ) -> Result<MemberView, StoreError> {
        let mut members = self.members.lock().unwrap();
        let member = members
            .iter_mut()
            .find(|member| member.user_id == user_id)
            .ok_or_else(|| StoreError::not_found("membership", user_id))?;
        member.role = role;
        Ok(member.clone())
    }

    async fn remove_member(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        user_id: UserId,
    ) -> Result<(), StoreError> {
        let mut members = self.members.lock().unwrap();
        let before = members.len();
        members.retain(|member| member.user_id != user_id);
        if members.len() == before {
            return Err(StoreError::not_found("membership", user_id));
        }
        Ok(())
    }

    async fn create_invitation(
        &self,
        _tenant_id: TenantId,
        space_id: SpaceId,
        _created_by: UserId,
        email: &str,
        role: Role,
    ) -> Result<CreatedInvitationView, StoreError> {
        let token = "lanting_invite_test_token".to_owned();
        let invitation = InvitationView {
            id: Uuid::new_v4(),
            space_id,
            email: email.to_owned(),
            role,
            expires_at: timestamp(),
            accepted_at: None,
            revoked_at: None,
            created_at: timestamp(),
        };
        self.invitations
            .lock()
            .unwrap()
            .push((invitation.clone(), token.clone()));
        Ok(CreatedInvitationView { invitation, token })
    }

    async fn list_invitations(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
    ) -> Result<Vec<InvitationView>, StoreError> {
        Ok(self
            .invitations
            .lock()
            .unwrap()
            .iter()
            .map(|(view, _)| view.clone())
            .collect())
    }

    async fn revoke_invitation(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        invitation_id: Uuid,
    ) -> Result<(), StoreError> {
        let mut invitations = self.invitations.lock().unwrap();
        let (view, _) = invitations
            .iter_mut()
            .find(|(view, _)| view.id == invitation_id)
            .ok_or_else(|| StoreError::not_found("invitation", invitation_id))?;
        view.revoked_at = Some(timestamp());
        Ok(())
    }

    async fn accept_invitation(
        &self,
        identity: &lanting_auth::AuthenticatedIdentity,
        token: &str,
    ) -> Result<MeView, StoreError> {
        let mut invitations = self.invitations.lock().unwrap();
        let (view, _) = invitations
            .iter_mut()
            .find(|(view, plaintext)| {
                plaintext == token && view.accepted_at.is_none() && view.revoked_at.is_none()
            })
            .ok_or_else(|| StoreError::not_found("invitation", token))?;
        view.accepted_at = Some(timestamp());
        let membership = MembershipView {
            space_id: view.space_id,
            space_name: "Invited Space".to_owned(),
            space_description: String::new(),
            parent_space_id: None,
            inherit_from_parent: true,
            role: view.role,
            created_at: timestamp(),
        };
        self.spaces.lock().unwrap().push(membership.clone());
        let memberships = self.spaces.lock().unwrap().clone();
        Ok(MeView {
            user_id: identity.user_id,
            email: identity.email.clone().unwrap_or_else(|| view.email.clone()),
            display_name: identity
                .display_name
                .clone()
                .unwrap_or_else(|| "Invited Member".to_owned()),
            tenant_id: identity.tenant_id,
            memberships,
            preferences: self.preferences.lock().unwrap().clone(),
            must_change_password: false,
            setup_completed: true,
        })
    }

    async fn complete_saml_login(
        &self,
        input: SamlLoginCompletion,
    ) -> Result<Option<UserId>, StoreError> {
        if !self
            .saml_assertions
            .lock()
            .unwrap()
            .insert(input.assertion_id.clone())
        {
            return Ok(None);
        }
        let user_id = *self
            .saml_identities
            .lock()
            .unwrap()
            .entry((input.issuer.clone(), input.subject.clone()))
            .or_insert_with(|| UserId::new(Uuid::new_v4()));
        self.saml_codes.lock().unwrap().insert(
            input.code_hash.clone(),
            SamlAuthCodeRow {
                tenant_id: input.tenant_id,
                user_id,
                issuer: input.issuer,
                subject: input.subject,
                email: input.email,
                display_name: input.display_name,
                redirect_uri: input.redirect_uri,
                client_state: input.client_state,
                expires_at: input.code_expires_at,
                consumed_at: None,
                created_at: Utc::now(),
            },
        );
        Ok(Some(user_id))
    }

    async fn consume_saml_auth_code(
        &self,
        code_hash: &str,
    ) -> Result<Option<SamlAuthCodeRow>, StoreError> {
        let mut codes = self.saml_codes.lock().unwrap();
        let Some(row) = codes.get_mut(code_hash) else {
            return Ok(None);
        };
        if row.consumed_at.is_some() || row.expires_at <= Utc::now() {
            return Ok(None);
        }
        row.consumed_at = Some(Utc::now());
        Ok(Some(row.clone()))
    }

    async fn create_saml_auth_request(
        &self,
        input: SamlAuthRequestInput,
    ) -> Result<SamlAuthRequestRow, StoreError> {
        let row = SamlAuthRequestRow {
            relay_state: input.relay_state.clone(),
            request_id: input.request_id,
            redirect_uri: input.redirect_uri,
            client_state: input.client_state,
            expires_at: input.expires_at,
            created_at: Utc::now(),
        };
        self.saml_requests
            .lock()
            .unwrap()
            .insert(input.relay_state, row.clone());
        Ok(row)
    }

    async fn consume_saml_auth_request(
        &self,
        relay_state: &str,
    ) -> Result<Option<SamlAuthRequestRow>, StoreError> {
        let row = self.saml_requests.lock().unwrap().remove(relay_state);
        Ok(row.filter(|row| row.expires_at > Utc::now()))
    }

    async fn ready(&self) -> Result<(), StoreError> {
        Ok(())
    }

    async fn list_audit_events(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        limit: i64,
    ) -> Result<Vec<AuditEventView>, StoreError> {
        let events = self.audit_events.lock().unwrap();
        Ok(events
            .iter()
            .rev()
            .take(limit.clamp(1, 500) as usize)
            .cloned()
            .collect())
    }

    async fn list_audit_events_filtered(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _from: Option<DateTime<Utc>>,
        _to: Option<DateTime<Utc>>,
        action: Option<&str>,
        limit: i64,
    ) -> Result<Vec<AuditEventView>, StoreError> {
        let events = self.audit_events.lock().unwrap();
        Ok(events
            .iter()
            .rev()
            .filter(|event| action.is_none_or(|action| event.action == action))
            .take(limit.clamp(1, 5000) as usize)
            .cloned()
            .collect())
    }
}

fn state(role: Role, backend: MockBackend) -> (AppState, Arc<CancelRegistry>) {
    let cancel = Arc::new(CancelRegistry::memory());
    let state = AppState::new(Arc::new(backend), auth_state(role), None, cancel.clone());
    (state, cancel)
}

struct SamlTestResolver;

#[async_trait]
impl PrincipalResolver for SamlTestResolver {
    async fn resolve(
        &self,
        identity: &lanting_auth::AuthenticatedIdentity,
        _requested_space: Option<SpaceId>,
    ) -> Result<Principal, lanting_auth::AuthError> {
        Ok(Principal {
            tenant_id: identity.tenant_id,
            space_id: space_id(),
            user_id: identity.user_id,
            role: Role::Owner,
        })
    }
}

struct ServiceAccountTestResolver;

#[async_trait]
impl AccessTokenResolver for ServiceAccountTestResolver {
    async fn resolve(
        &self,
        token: &str,
        _requested_space: Option<SpaceId>,
    ) -> Result<Option<Principal>, lanting_auth::AuthError> {
        if token != "lanting_sa_test-token" {
            return Ok(None);
        }
        Ok(Some(principal_for(
            UserId::new(Uuid::from_u128(0x99)),
            Role::Member,
        )))
    }
}

fn state_with_quota(role: Role, backend: MockBackend, quota: Quota) -> AppState {
    state(role, backend).0.with_quota(quota)
}

struct FixedBuilderVerifier(bool);

#[async_trait]
impl BuilderDomainVerifier for FixedBuilderVerifier {
    async fn verify(&self, _domain: &str, _token: &str) -> Result<bool, String> {
        Ok(self.0)
    }
}

#[derive(Clone, Default)]
struct RecordingComputerOps {
    commands: Arc<Mutex<Vec<String>>>,
    browser_requests: Arc<Mutex<Vec<lanting_computerd::browser::BrowserRequest>>>,
}

#[async_trait]
impl ComputerOps for RecordingComputerOps {
    async fn exec(
        &self,
        _computer_id: ComputerId,
        request: lanting_computerd::ops::ExecRequest,
    ) -> Result<lanting_computerd::ops::ExecResponse, ComputerOpsError> {
        self.commands.lock().unwrap().push(request.command.clone());
        let failed = request.command.contains("fail");
        Ok(lanting_computerd::ops::ExecResponse {
            stdout: if failed {
                String::new()
            } else {
                "ok\n".to_owned()
            },
            stderr: if failed {
                "setup failed".to_owned()
            } else {
                String::new()
            },
            exit_code: Some(if failed { 1 } else { 0 }),
            stdout_truncated: false,
            stderr_truncated: false,
        })
    }

    async fn list(
        &self,
        _computer_id: ComputerId,
        _path: &str,
    ) -> Result<lanting_computerd::ops::FsListing, ComputerOpsError> {
        Err(ComputerOpsError {
            status: 503,
            code: "computer_daemon_unavailable".to_owned(),
            message: "not used".to_owned(),
        })
    }

    async fn read(
        &self,
        _computer_id: ComputerId,
        _path: &str,
    ) -> Result<lanting_computerd::ops::FsContent, ComputerOpsError> {
        Err(ComputerOpsError {
            status: 503,
            code: "computer_daemon_unavailable".to_owned(),
            message: "not used".to_owned(),
        })
    }

    async fn write(
        &self,
        _computer_id: ComputerId,
        _request: lanting_computerd::ops::FsWriteRequest,
    ) -> Result<(), ComputerOpsError> {
        Err(ComputerOpsError {
            status: 503,
            code: "computer_daemon_unavailable".to_owned(),
            message: "not used".to_owned(),
        })
    }

    async fn browser(
        &self,
        _computer_id: ComputerId,
        request: lanting_computerd::browser::BrowserRequest,
    ) -> Result<lanting_computerd::browser::BrowserResponse, ComputerOpsError> {
        self.browser_requests.lock().unwrap().push(request.clone());
        Ok(lanting_computerd::browser::BrowserResponse {
            action: request.action,
            url: request
                .url
                .unwrap_or_else(|| "https://example.com/".to_owned()),
            title: "Example Domain".to_owned(),
            text: "Example Domain".to_owned(),
            elements: vec![lanting_computerd::browser::BrowserElement {
                ref_id: "1".to_owned(),
                tag: "a".to_owned(),
                text: "More information".to_owned(),
                href: Some("https://iana.org/domains/example".to_owned()),
                ..lanting_computerd::browser::BrowserElement::default()
            }],
            screenshot_png_base64: None,
        })
    }
}

fn router(role: Role, backend: MockBackend) -> Router {
    build_router(state(role, backend).0)
}

fn router_with_builder_verifier(role: Role, backend: MockBackend, verified: bool) -> Router {
    build_router(
        state(role, backend)
            .0
            .with_builder_verifier(Arc::new(FixedBuilderVerifier(verified))),
    )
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

fn request_from_peer(
    method: &str,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
    peer: std::net::IpAddr,
    forwarded_for: Option<&str>,
) -> Request<Body> {
    let mut request = request(method, uri, token, body);
    request
        .extensions_mut()
        .insert(axum::extract::ConnectInfo(std::net::SocketAddr::new(
            peer, 43123,
        )));
    if let Some(forwarded_for) = forwarded_for {
        request.headers_mut().insert(
            "x-forwarded-for",
            axum::http::HeaderValue::from_str(forwarded_for).unwrap(),
        );
    }
    request
}

fn with_locked_chat_token(mut request: Request<Body>, token: &str) -> Request<Body> {
    request.headers_mut().insert(
        "x-lanting-locked-chat",
        HeaderValue::from_str(token).unwrap(),
    );
    request
}

fn raw_request(
    method: &str,
    uri: &str,
    token: Option<&str>,
    mime: &str,
    body: impl Into<Body>,
) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", mime);
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    builder.body(body.into()).unwrap()
}

async fn fake_s3_handler(
    axum::extract::State(objects): axum::extract::State<FakeS3Objects>,
    method: axum::http::Method,
    uri: axum::http::Uri,
    body: axum::body::Bytes,
) -> (StatusCode, Vec<u8>) {
    let key = uri.path().trim_start_matches("/lanting/").to_owned();
    match method.as_str() {
        "PUT" => {
            objects.lock().unwrap().insert(key, body.to_vec());
            (StatusCode::OK, Vec::new())
        }
        "GET" => match objects.lock().unwrap().get(&key).cloned() {
            Some(bytes) => (StatusCode::OK, bytes),
            None => (StatusCode::NOT_FOUND, Vec::new()),
        },
        "DELETE" => {
            objects.lock().unwrap().remove(&key);
            (StatusCode::NO_CONTENT, Vec::new())
        }
        _ => (StatusCode::METHOD_NOT_ALLOWED, Vec::new()),
    }
}

type FakeS3Objects = Arc<Mutex<HashMap<String, Vec<u8>>>>;

async fn start_fake_s3() -> (S3Store, FakeS3Objects) {
    let objects = Arc::new(Mutex::new(HashMap::new()));
    let app = Router::new()
        .fallback(fake_s3_handler)
        .with_state(objects.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (
        S3Store::new(
            format!("http://{address}"),
            "lanting",
            "us-east-1",
            "test-access",
            "test-secret",
        ),
        objects,
    )
}

/// A request carrying the WebSocket upgrade headers.
fn ws_request(uri: &str, token: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder()
        .method("GET")
        .uri(uri)
        .header("connection", "Upgrade")
        .header("upgrade", "websocket")
        .header("sec-websocket-version", "13")
        .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==");
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    builder.body(Body::empty()).unwrap()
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
async fn external_mcp_endpoint_lists_and_calls_platform_tools() {
    let app = router(
        Role::Owner,
        MockBackend::default().with_session(session_id()),
    );
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/mcp",
            Some(TOKEN),
            Some(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/list",
                "params": {}
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["result"]["tools"].as_array().unwrap().len(), 2);

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/mcp",
            Some(TOKEN),
            Some(json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {"name": "list_sessions", "arguments": {}}
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["result"]["isError"], json!(false));
    assert!(
        body["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains(&session_id().to_string())
    );
}

#[tokio::test]
async fn personal_access_tokens_authenticate_mcp_and_can_be_revoked() {
    let app = router(Role::Owner, MockBackend::default());
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/api-keys",
            Some(TOKEN),
            Some(json!({"name": "ci", "scopes": ["read_session"]})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let created = body_json(response).await;
    let pat = created["token"].as_str().unwrap().to_owned();
    let id = created["id"].as_str().unwrap().to_owned();

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/mcp",
            Some(&pat),
            Some(json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let response = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/api-keys/{id}"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);

    let response = app
        .oneshot(request(
            "POST",
            "/mcp",
            Some(&pat),
            Some(json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn service_accounts_manage_roles_tokens_and_enabled_state() {
    let app = router(Role::Owner, MockBackend::default());
    let invalid = app
        .clone()
        .oneshot(request(
            "POST",
            "/service-accounts",
            Some(TOKEN),
            Some(json!({"name": "release", "role": "superuser"})),
        ))
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(invalid).await["code"],
        json!("invalid_service_account_role")
    );

    let created = app
        .clone()
        .oneshot(request(
            "POST",
            "/service-accounts",
            Some(TOKEN),
            Some(json!({"name": "release-automation", "role": "member"})),
        ))
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let created = body_json(created).await;
    let account_id = created["id"].as_str().unwrap().to_owned();
    assert_eq!(created["name"], json!("release-automation"));
    assert_eq!(created["role"], json!("member"));
    assert_eq!(created["enabled"], json!(true));

    let disabled = app
        .clone()
        .oneshot(request(
            "PATCH",
            &format!("/service-accounts/{account_id}"),
            Some(TOKEN),
            Some(json!({"enabled": false})),
        ))
        .await
        .unwrap();
    assert_eq!(disabled.status(), StatusCode::OK);
    assert_eq!(body_json(disabled).await["enabled"], json!(false));

    let rejected_token = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/service-accounts/{account_id}/tokens"),
            Some(TOKEN),
            Some(json!({"name": "runner", "ttl": 3600})),
        ))
        .await
        .unwrap();
    assert_eq!(rejected_token.status(), StatusCode::CONFLICT);

    app.clone()
        .oneshot(request(
            "PATCH",
            &format!("/service-accounts/{account_id}"),
            Some(TOKEN),
            Some(json!({"enabled": true})),
        ))
        .await
        .unwrap();

    let invalid_scopes = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/service-accounts/{account_id}/tokens"),
            Some(TOKEN),
            Some(json!({"name": "runner", "scopes": ["other"], "ttl": 3600})),
        ))
        .await
        .unwrap();
    assert_eq!(invalid_scopes.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(invalid_scopes).await["code"],
        json!("invalid_service_account_scopes")
    );

    let created_token = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/service-accounts/{account_id}/tokens"),
            Some(TOKEN),
            Some(json!({
                "name": "production-runner",
                "scopes": ["codex", "codex"],
                "ttl": 3600
            })),
        ))
        .await
        .unwrap();
    assert_eq!(created_token.status(), StatusCode::CREATED);
    let created_token = body_json(created_token).await;
    let token_id = created_token["id"].as_str().unwrap().to_owned();
    assert!(
        created_token["token"]
            .as_str()
            .is_some_and(|token| token.starts_with("lanting_sa_"))
    );
    assert_eq!(created_token["scopes"], json!(["codex"]));
    assert_eq!(created_token["revoked_at"], Value::Null);

    let listed = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/service-accounts/{account_id}/tokens"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    let listed = body_json(listed).await;
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert!(listed[0].get("token").is_none());

    let revoked = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/service-accounts/{account_id}/tokens/{token_id}"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(revoked.status(), StatusCode::OK);
    assert!(body_json(revoked).await["revoked_at"].is_string());

    let deleted = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/service-accounts/{account_id}"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(deleted.status(), StatusCode::NO_CONTENT);
    let listed = app
        .oneshot(request("GET", "/service-accounts", Some(TOKEN), None))
        .await
        .unwrap();
    assert!(body_json(listed).await.as_array().unwrap().is_empty());
}

#[tokio::test]
async fn service_account_tokens_authenticate_regular_gateway_requests() {
    let auth =
        auth_state(Role::Owner).with_access_token_resolver(Arc::new(ServiceAccountTestResolver));
    let app = build_router(AppState::new(
        Arc::new(MockBackend::default()),
        auth,
        None,
        Arc::new(CancelRegistry::memory()),
    ));

    let accepted = app
        .clone()
        .oneshot(request(
            "GET",
            "/sessions",
            Some("lanting_sa_test-token"),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(accepted.status(), StatusCode::OK);

    let rejected = app
        .oneshot(request(
            "GET",
            "/sessions",
            Some("lanting_sa_unknown-token"),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(rejected.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn members_cannot_create_service_accounts() {
    let app = router(Role::Member, MockBackend::default());
    let response = app
        .oneshot(request(
            "POST",
            "/service-accounts",
            Some(TOKEN),
            Some(json!({"name": "release-automation"})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn workspace_import_previews_imports_and_respects_permissions() {
    let payload = json!({
        "custom_instructions": "Run focused tests before committing.",
        "projects": [{
            "name": "Imported project",
            "instructions": "Use Rust and keep changes focused.",
            "default_model": "mock-model"
        }],
        "chats": [{
            "title": "Imported chat",
            "project": "Imported project",
            "messages": [
                {"role": "user", "content": "Hello"},
                {"role": "assistant", "content": "Hi"}
            ]
        }],
        "memories": [{"content": "Prefers concise answers"}],
        "prompts": [{"title": "Review", "body": "Review this change"}],
        "skills": [{
            "name": "concise-writer",
            "description": "Writes concise copy",
            "version": "1.0.0",
            "body": "Write clearly and concisely."
        }],
        "mcp_servers": [{
            "name": "docs",
            "transport": "http",
            "endpoint": "https://mcp.example.invalid/mcp",
            "approval_policy": "ask"
        }],
        "hooks": [{
            "name": "prompt-audit",
            "event": "UserPromptSubmit",
            "handler_type": "command",
            "command": "jq -e '.prompt | length > 0'"
        }],
        "agents": [{
            "name": "reviewer",
            "description": "Reviews code",
            "system_prompt": "Review changes carefully.",
            "model": "mock-model"
        }]
    });
    let app = router(Role::Owner, MockBackend::default());
    let preview = app
        .clone()
        .oneshot(request(
            "POST",
            "/imports/preview",
            Some(TOKEN),
            Some(json!({"source": "cursor", "payload": payload.clone()})),
        ))
        .await
        .unwrap();
    assert_eq!(preview.status(), StatusCode::OK);
    let preview = body_json(preview).await;
    assert_eq!(preview["source"], json!("cursor"));
    assert_eq!(preview["counts"]["projects"], json!(1));
    assert_eq!(preview["counts"]["messages"], json!(2));
    assert_eq!(preview["counts"]["agents"], json!(1));
    assert!(
        preview["needs_setup"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value.as_str().unwrap_or_default().contains("credentials"))
    );

    let imported = app
        .clone()
        .oneshot(request(
            "POST",
            "/imports",
            Some(TOKEN),
            Some(json!({"source": "cursor", "payload": payload.clone()})),
        ))
        .await
        .unwrap();
    assert_eq!(imported.status(), StatusCode::CREATED);
    let imported = body_json(imported).await;
    assert_eq!(imported["imported"]["custom_instructions"], json!(1));
    assert_eq!(imported["imported"]["projects"], json!(1));
    assert_eq!(imported["imported"]["messages"], json!(2));
    assert_eq!(imported["imported"]["skills"], json!(1));
    assert_eq!(imported["imported"]["mcp_servers"], json!(1));
    assert_eq!(imported["imported"]["hooks"], json!(1));
    assert_eq!(imported["imported"]["agents"], json!(1));

    let reimported = app
        .clone()
        .oneshot(request(
            "POST",
            "/imports",
            Some(TOKEN),
            Some(json!({"source": "cursor", "payload": payload.clone()})),
        ))
        .await
        .unwrap();
    assert_eq!(reimported.status(), StatusCode::CREATED);
    let reimported = body_json(reimported).await;
    assert_eq!(reimported["skipped"]["projects"], json!(1));
    assert_eq!(reimported["skipped"]["chats"], json!(1));
    assert_eq!(reimported["skipped"]["messages"], json!(2));
    assert_eq!(reimported["skipped"]["agents"], json!(1));

    let invalid = app
        .clone()
        .oneshot(request(
            "POST",
            "/imports",
            Some(TOKEN),
            Some(json!({"source": "unknown", "payload": {}})),
        ))
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(invalid).await["code"],
        json!("invalid_import_source")
    );

    let member = router(Role::Member, MockBackend::default());
    let member_import = member
        .clone()
        .oneshot(request(
            "POST",
            "/imports",
            Some(TOKEN),
            Some(json!({"source": "claude-code", "payload": payload.clone()})),
        ))
        .await
        .unwrap();
    assert_eq!(member_import.status(), StatusCode::CREATED);
    let member_import = body_json(member_import).await;
    assert_eq!(member_import["imported"]["skills"], json!(0));
    assert_eq!(member_import["imported"]["mcp_servers"], json!(0));
    assert_eq!(member_import["imported"]["hooks"], json!(0));
    assert!(
        member_import["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value
                .as_str()
                .unwrap_or_default()
                .contains("owner or admin"))
    );

    let viewer = router(Role::Viewer, MockBackend::default());
    let denied = viewer
        .oneshot(request(
            "POST",
            "/imports/preview",
            Some(TOKEN),
            Some(json!({"source": "generic", "payload": {}})),
        ))
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn scim_directory_provisions_updates_and_deactivates_users() {
    let app = router(Role::Owner, MockBackend::default());
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/api-keys",
            Some(TOKEN),
            Some(json!({"name": "okta", "scopes": ["scim"]})),
        ))
        .await
        .unwrap();
    let created_pat = body_json(response).await;
    let scim_token = created_pat["token"].as_str().unwrap().to_owned();

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            "/scim/v2/ServiceProviderConfig",
            Some(&scim_token),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "application/scim+json");
    let config = body_json(response).await;
    assert_eq!(config["patch"]["supported"], true);
    assert_eq!(config["filter"]["maxResults"], 200);

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/scim/v2/Users",
            Some(&scim_token),
            Some(json!({
                "schemas": ["urn:ietf:params:scim:schemas:core:2.0:User"],
                "externalId": "employee-42",
                "userName": "Scim.User@Example.Invalid",
                "displayName": "SCIM User",
                "active": true
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(
        response.headers()["location"]
            .to_str()
            .unwrap()
            .split('/')
            .count(),
        5
    );
    let user = body_json(response).await;
    let user_id = user["id"].as_str().unwrap().to_owned();
    assert_eq!(user["userName"], "scim.user@example.invalid");
    assert_eq!(user["externalId"], "employee-42");
    assert_eq!(user["roles"][0]["value"], "member");
    assert_eq!(user["active"], true);

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            "/scim/v2/Users?filter=userName%20eq%20%22scim.user%40example.invalid%22",
            Some(&scim_token),
            None,
        ))
        .await
        .unwrap();
    let list = body_json(response).await;
    assert_eq!(list["totalResults"], 1);
    assert_eq!(list["Resources"][0]["id"], user_id);

    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            &format!("/scim/v2/Users/{user_id}"),
            Some(&scim_token),
            Some(json!({
                "schemas": ["urn:ietf:params:scim:api:messages:2.0:PatchOp"],
                "Operations": [
                    {"op": "replace", "path": "displayName", "value": "Ada Lovelace"},
                    {"op": "replace", "path": "active", "value": false}
                ]
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let patched = body_json(response).await;
    assert_eq!(patched["displayName"], "Ada Lovelace");
    assert_eq!(patched["active"], false);

    let response = app
        .clone()
        .oneshot(request("GET", "/members", Some(TOKEN), None))
        .await
        .unwrap();
    let members = body_json(response).await;
    assert!(
        !members
            .as_array()
            .unwrap()
            .iter()
            .any(|member| member["user_id"] == user_id)
    );

    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            &format!("/scim/v2/Users/{user_id}"),
            Some(&scim_token),
            Some(json!({
                "Operations": [{"op": "replace", "path": "active", "value": true}]
            })),
        ))
        .await
        .unwrap();
    let reactivated = body_json(response).await;
    assert_eq!(reactivated["active"], true);
    assert_eq!(reactivated["roles"][0]["value"], "member");

    let response = app
        .clone()
        .oneshot(request(
            "PUT",
            "/scim/v2/Groups/admin",
            Some(&scim_token),
            Some(json!({
                "displayName": "Admin",
                "members": [{"value": user_id}]
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await["members"][0]["value"], user_id);

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/scim/v2/Users/{user_id}"),
            Some(&scim_token),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(body_json(response).await["roles"][0]["value"], "admin");

    let response = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/scim/v2/Users/{user_id}"),
            Some(&scim_token),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/scim/v2/Users/{user_id}"),
            Some(&scim_token),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(body_json(response).await["active"], false);
}

#[tokio::test]
async fn scim_requires_a_scoped_admin_pat() {
    let app = router(Role::Owner, MockBackend::default());
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/api-keys",
            Some(TOKEN),
            Some(json!({"name": "read-only", "scopes": ["read_session"]})),
        ))
        .await
        .unwrap();
    let unscoped = body_json(response).await["token"]
        .as_str()
        .unwrap()
        .to_owned();

    let response = app
        .clone()
        .oneshot(request("GET", "/scim/v2/Users", Some(&unscoped), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(response.headers()["content-type"], "application/scim+json");
    let body = body_json(response).await;
    assert_eq!(
        body["schemas"][0],
        "urn:ietf:params:scim:api:messages:2.0:Error"
    );

    let response = app
        .oneshot(request("GET", "/scim/v2/Users", Some("invalid"), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(response.headers().contains_key("www-authenticate"));
}

#[tokio::test]
async fn memories_can_be_created_pinned_and_deleted() {
    let backend = MockBackend::default();
    let foreign_id = lanting_store::MemoryId::new(Uuid::from_u128(0xbeef_1000));
    backend.memories.lock().unwrap().push(MemoryView {
        id: foreign_id,
        scope: lanting_store::MemoryScope::User,
        content: "another member's private memory".to_owned(),
        pinned: false,
        project_id: None,
        user_id: Some(UserId::new(Uuid::from_u128(0xdead))),
        source_session_id: None,
        source_message_id: None,
        created_at: timestamp(),
        updated_at: timestamp(),
    });
    let app = build_router(state(Role::Member, backend).0);
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/memories",
            Some(TOKEN),
            Some(json!({"scope": "user", "content": "prefer concise answers"})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let memory = body_json(response).await;
    let id = memory["id"].as_str().unwrap();

    let response = app
        .clone()
        .oneshot(request("GET", "/memories", Some(TOKEN), None))
        .await
        .unwrap();
    let listed = body_json(response).await;
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["content"], "prefer concise answers");

    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            &format!("/memories/{foreign_id}"),
            Some(TOKEN),
            Some(json!({"pinned": true})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            &format!("/memories/{id}"),
            Some(TOKEN),
            Some(json!({"pinned": true})),
        ))
        .await
        .unwrap();
    assert_eq!(body_json(response).await["pinned"], json!(true));

    let response = app
        .oneshot(request(
            "DELETE",
            &format!("/memories/{id}"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn requests_over_the_per_user_bucket_are_429() {
    let app = build_router(
        state(Role::Owner, MockBackend::default())
            .0
            .with_rate_limiter(RateLimiter::new(0.001, 1.0)),
    );

    let first = app
        .clone()
        .oneshot(request("GET", "/sessions", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(first.status(), StatusCode::OK);

    let second = app
        .oneshot(request("GET", "/sessions", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(second.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body_json(second).await["code"], json!("rate_limited"));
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
    // The M1 fields are part of the session shape.
    assert_eq!(sessions[0]["pinned"], json!(false));
    assert_eq!(sessions[0]["archived"], json!(false));
    assert!(sessions[0].as_object().unwrap().contains_key("project_id"));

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
async fn group_chat_participants_and_message_authors_roundtrip() {
    let backend = Arc::new(MockBackend::default());
    let member_id = UserId::new(Uuid::from_u128(0xbeef));
    backend.members.lock().unwrap().push(MemberView {
        user_id: member_id,
        email: "bea@example.invalid".to_owned(),
        display_name: "Bea".to_owned(),
        role: Role::Member,
        created_at: timestamp(),
    });
    let state = AppState::new(
        backend.clone(),
        auth_state(Role::Owner),
        None,
        Arc::new(CancelRegistry::memory()),
    );
    let app = build_router(state);
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/sessions",
            Some(TOKEN),
            Some(json!({
                "title": "Team",
                "group_chat": true,
                "participant_user_ids": [member_id],
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let session = body_json(response).await;
    assert_eq!(session["group_chat"], true);
    let id = session["id"].as_str().unwrap();

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/sessions/{id}/participants"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    let participants = body_json(response).await;
    assert_eq!(participants.as_array().unwrap().len(), 2);
    assert!(
        participants
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["user_id"] == json!(member_id.to_string())
                && item["display_name"] == json!("Bea"))
    );

    let response = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/sessions/{id}/participants/{member_id}"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{id}/runs"),
            Some(TOKEN),
            Some(json!({"input": {"type": "text", "text": "hello team"}})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let response = app
        .oneshot(request(
            "GET",
            &format!("/sessions/{id}/message-authors"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    let authors = body_json(response).await;
    assert_eq!(authors.as_array().unwrap().len(), 1);
    assert!(authors[0]["message_id"].is_string());
    assert!(authors[0]["user_id"].is_string());
}

#[tokio::test]
async fn group_chat_messages_only_start_runs_on_explicit_chatgpt_mentions() {
    let backend = Arc::new(MockBackend::default());
    let member_id = UserId::new(Uuid::from_u128(0xbeef));
    backend.members.lock().unwrap().push(MemberView {
        user_id: member_id,
        email: "bea@example.invalid".to_owned(),
        display_name: "Bea".to_owned(),
        role: Role::Member,
        created_at: timestamp(),
    });
    let state = AppState::new(
        backend.clone(),
        auth_state(Role::Owner),
        None,
        Arc::new(CancelRegistry::memory()),
    );
    let app = build_router(state);

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/sessions",
            Some(TOKEN),
            Some(json!({
                "title": "Team",
                "group_chat": true,
                "participant_user_ids": [member_id],
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let session = body_json(response).await;
    let id = session["id"].as_str().unwrap();

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{id}/messages"),
            Some(TOKEN),
            Some(json!({"input": {"type": "text", "text": "hello team"}})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let human = body_json(response).await;
    assert!(human["message"]["id"].is_string());
    assert_eq!(human["message"]["run_id"], Value::Null);
    assert_eq!(human["run"], Value::Null);
    assert!(backend.runs.lock().unwrap().is_empty());

    let message_id = human["message"]["id"].as_str().unwrap();
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{id}/reads"),
            Some(TOKEN),
            Some(json!({"message_id": message_id})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let cursor = body_json(response).await;
    assert_eq!(cursor["last_read_message_id"], json!(message_id));

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/sessions/{id}/reads"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let cursors = body_json(response).await;
    assert_eq!(cursors.as_array().unwrap().len(), 1);
    assert_eq!(cursors[0]["last_read_message_id"], json!(message_id));

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{id}/messages"),
            Some(TOKEN),
            Some(json!({
                "input": {"type": "text", "text": "@chatgptfoo is a handle"}
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let not_a_mention = body_json(response).await;
    assert_eq!(not_a_mention["run"], Value::Null);
    assert!(not_a_mention["message"]["id"].is_string());
    assert!(backend.runs.lock().unwrap().is_empty());

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{id}/messages"),
            Some(TOKEN),
            Some(json!({
                "input": {"type": "text", "text": "@chatgpt summarize this"}
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let assistant = body_json(response).await;
    assert_eq!(assistant["message"], Value::Null);
    assert!(assistant["run"]["id"].is_string());
    assert_eq!(backend.runs.lock().unwrap().len(), 1);
    assert_eq!(
        backend
            .messages
            .lock()
            .unwrap()
            .iter()
            .filter(|message| message.run_id.is_some())
            .count(),
        1
    );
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
    // named event, `data:` is the `lanting_types::RunEvent` envelope that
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

// ---------------------------------------------------------------------------
// Projects
// ---------------------------------------------------------------------------

#[tokio::test]
async fn projects_roundtrip_through_the_api() {
    let app = router(Role::Member, MockBackend::default());

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/projects",
            Some(TOKEN),
            Some(json!({
                "name": "  Demo project  ",
                "instructions": "be brief",
                "default_model": "mock-model"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let project = body_json(response).await;
    assert_eq!(project["id"], json!(project_id().to_string()));
    assert_eq!(project["name"], json!("Demo project"));
    assert_eq!(project["instructions"], json!("be brief"));
    assert_eq!(project["default_model"], json!("mock-model"));
    assert!(project["created_at"].is_string());

    let response = app
        .clone()
        .oneshot(request("GET", "/projects", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await.as_array().unwrap().len(), 1);

    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            &format!("/projects/{}", project_id()),
            Some(TOKEN),
            Some(json!({ "name": "renamed", "default_model": null })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let updated = body_json(response).await;
    assert_eq!(updated["name"], json!("renamed"));
    assert_eq!(updated["instructions"], json!("be brief"));
    assert_eq!(updated["default_model"], Value::Null);

    let response = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/projects/{}", project_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);

    let unknown = ProjectId::new(Uuid::from_u128(0xdead));
    let response = app
        .oneshot(request(
            "DELETE",
            &format!("/projects/{unknown}"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn shared_projects_expose_safe_templates_and_import_as_copies() {
    let backend = MockBackend::default();
    backend.projects.lock().unwrap().push(ProjectView {
        id: project_id(),
        name: "Research".to_owned(),
        instructions: "Cite every source".to_owned(),
        default_model: Some("mock-model".to_owned()),
        repository_url: None,
        visibility: "space".to_owned(),
        created_by_user_id: None,
        role: "owner".to_owned(),
        created_at: timestamp(),
    });
    backend.sessions.lock().unwrap().push(SessionView {
        id: session_id(),
        title: "Market map".to_owned(),
        pinned: false,
        archived: false,
        temporary: false,
        group_chat: false,
        project_id: Some(project_id()),
        created_at: timestamp(),
        updated_at: timestamp(),
    });
    backend.collections.lock().unwrap().push(CollectionView {
        id: collection_id(),
        project_id: Some(project_id()),
        name: "Sources".to_owned(),
        created_at: timestamp(),
    });
    backend.documents.lock().unwrap().push(DocumentView {
        id: document_id(),
        collection_id: Some(collection_id()),
        name: "brief.pdf".to_owned(),
        mime: "application/pdf".to_owned(),
        byte_size: 1024,
        object_key: None,
        status: DocumentStatus::Ready,
        error: None,
        created_at: timestamp(),
    });
    let app = router(Role::Owner, backend);

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/projects/{}/shares", project_id()),
            Some(TOKEN),
            Some(json!({ "expires_in_hours": 24 })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let created = body_json(response).await;
    let token = created["token"].as_str().unwrap().to_owned();
    let share_id = created["share"]["id"].as_str().unwrap().to_owned();
    assert_eq!(created["path"], format!("/project-shares/{token}"));
    assert!(created["share"]["expires_at"].is_string());

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/projects/{}/shares", project_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await.as_array().unwrap().len(), 1);

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/project-shares/{token}"),
            None,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let html = String::from_utf8(body.to_vec()).unwrap();
    assert!(html.contains("Research"));
    assert!(html.contains("Cite every source"));
    assert!(html.contains("Market map"));
    assert!(html.contains("brief.pdf"));
    assert!(html.contains(&token));
    assert!(html.contains("message bodies, file contents and member details remain private"));

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/project-shares/{token}/json"),
            None,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let profile = body_json(response).await;
    assert_eq!(profile["name"], "Research");
    assert_eq!(profile["instructions"], "Cite every source");
    assert_eq!(profile["default_model"], "mock-model");
    assert_eq!(profile["session_titles"], json!(["Market map"]));
    assert_eq!(profile["file_names"], json!(["brief.pdf"]));
    assert!(profile.get("messages").is_none());
    assert!(profile.get("documents").is_none());

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/project-shares/{token}/import"),
            Some(TOKEN),
            Some(json!({})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let imported = body_json(response).await;
    assert_eq!(imported["name"], "Research (1)");
    assert_eq!(imported["instructions"], "Cite every source");
    assert_eq!(imported["default_model"], "mock-model");

    let response = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/project-shares/{share_id}"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(body_json(response).await["revoked_at"].is_string());

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/project-shares/{token}"),
            None,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    let response = app
        .oneshot(request(
            "POST",
            &format!("/project-shares/{token}/import"),
            Some(TOKEN),
            Some(json!({})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn private_projects_manage_collaborators_and_filter_visibility() {
    let collaborator_id = UserId::new(Uuid::from_u128(0x22));
    let backend = MockBackend::default();
    backend.members.lock().unwrap().push(MemberView {
        user_id: collaborator_id,
        email: "collaborator@example.invalid".to_owned(),
        display_name: "Collaborator".to_owned(),
        role: Role::Member,
        created_at: timestamp(),
    });
    let app = router(Role::Owner, backend);
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/projects",
            Some(TOKEN),
            Some(json!({
                "name": "Private research",
                "instructions": "Keep private",
                "visibility": "private"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let project = body_json(response).await;
    assert_eq!(project["visibility"], "private");
    assert_eq!(project["role"], "owner");
    assert_eq!(
        project["created_by_user_id"],
        json!(UserId::new(Uuid::from_u128(0x0e)).to_string())
    );

    let response = app
        .clone()
        .oneshot(request(
            "PUT",
            &format!("/projects/{}/members/{collaborator_id}", project_id()),
            Some(TOKEN),
            Some(json!({ "role": "viewer" })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await["role"], "viewer");

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/projects/{}/members", project_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    let members = body_json(response).await;
    assert_eq!(members.as_array().unwrap().len(), 2);
    assert!(members.as_array().unwrap().iter().any(|member| {
        member["user_id"] == json!(collaborator_id.to_string()) && member["role"] == "viewer"
    }));

    let response = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/projects/{}/members/{collaborator_id}", project_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn private_project_access_is_enforced_for_collaborators() {
    let owner_id = UserId::new(Uuid::from_u128(0x0e));
    let collaborator_id = UserId::new(Uuid::from_u128(0x22));
    let backend = MockBackend::default();
    backend.members.lock().unwrap().push(MemberView {
        user_id: collaborator_id,
        email: "collaborator@example.invalid".to_owned(),
        display_name: "Collaborator".to_owned(),
        role: Role::Member,
        created_at: timestamp(),
    });
    let owner = principal_for(owner_id, Role::Owner);
    let collaborator = principal_for(collaborator_id, Role::Member);
    let project = crate::state::scope_actor(
        owner,
        backend.create_project(
            tenant_id(),
            space_id(),
            NewProjectInput {
                name: "Private".to_owned(),
                instructions: String::new(),
                default_model: None,
                repository_url: None,
                visibility: "private".to_owned(),
            },
        ),
    )
    .await
    .unwrap();

    let hidden =
        crate::state::scope_actor(collaborator, backend.list_projects(tenant_id(), space_id()))
            .await
            .unwrap();
    assert!(hidden.is_empty());

    crate::state::scope_actor(
        owner,
        backend.set_project_member(
            tenant_id(),
            space_id(),
            project.id,
            collaborator_id,
            "viewer",
        ),
    )
    .await
    .unwrap();
    let visible =
        crate::state::scope_actor(collaborator, backend.list_projects(tenant_id(), space_id()))
            .await
            .unwrap();
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].role, "viewer");

    let denied = crate::state::scope_actor(
        collaborator,
        backend.update_project(
            tenant_id(),
            project.id,
            ProjectPatch {
                name: Some("Denied".to_owned()),
                ..ProjectPatch::default()
            },
        ),
    )
    .await
    .unwrap_err();
    assert!(denied.is_not_found());
}

#[tokio::test]
async fn a_viewer_may_read_projects_but_not_write_them() {
    let app = router(
        Role::Viewer,
        MockBackend::default().with_project(project_id(), "seeded"),
    );

    let response = app
        .clone()
        .oneshot(request("GET", "/projects", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await[0]["name"], json!("seeded"));

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/projects/{}/shares", project_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/projects/{}/shares", project_id()),
            Some(TOKEN),
            Some(json!({})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/projects",
            Some(TOKEN),
            Some(json!({ "name": "nope" })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let response = app
        .oneshot(request(
            "PATCH",
            &format!("/projects/{}", project_id()),
            Some(TOKEN),
            Some(json!({ "name": "nope" })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_project_without_a_name_is_400() {
    let app = router(Role::Owner, MockBackend::default());

    let response = app
        .oneshot(request(
            "POST",
            "/projects",
            Some(TOKEN),
            Some(json!({ "name": "   " })),
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(response).await["code"], json!("empty_name"));
}

#[tokio::test]
async fn project_repository_url_is_validated_and_returned() {
    let app = router(Role::Owner, MockBackend::default());
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/projects",
            Some(TOKEN),
            Some(json!({
                "name": "Lanting",
                "repository_url": "git@github.com:lanting-ai-labs/lanting.git"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(
        body_json(response).await["repository_url"],
        json!("git@github.com:lanting-ai-labs/lanting.git")
    );

    let invalid = app
        .oneshot(request(
            "POST",
            "/projects",
            Some(TOKEN),
            Some(json!({
                "name": "Lanting",
                "repository_url": "https://user:secret@github.com/org/repo"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(invalid).await["code"],
        json!("invalid_repository_url")
    );
}

// ---------------------------------------------------------------------------
// Sessions (M1)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_session_can_be_patched_pinned_archived_and_reparented() {
    let app = router(
        Role::Member,
        MockBackend::default().with_session(session_id()),
    );

    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            &format!("/sessions/{}", session_id()),
            Some(TOKEN),
            Some(json!({
                "title": "  renamed  ",
                "pinned": true,
                "archived": true,
                "project_id": project_id()
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let session = body_json(response).await;
    assert_eq!(session["title"], json!("renamed"));
    assert_eq!(session["pinned"], json!(true));
    assert_eq!(session["archived"], json!(true));
    assert_eq!(session["project_id"], json!(project_id().to_string()));

    // Omitting a field leaves it alone; `null` detaches the project.
    let response = app
        .oneshot(request(
            "PATCH",
            &format!("/sessions/{}", session_id()),
            Some(TOKEN),
            Some(json!({ "project_id": null })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let session = body_json(response).await;
    assert_eq!(session["pinned"], json!(true));
    assert_eq!(session["project_id"], Value::Null);
}

#[tokio::test]
async fn session_drafts_are_saved_loaded_exported_and_cleared() {
    let app = router(
        Role::Member,
        MockBackend::default().with_session(session_id()),
    );
    let path = format!("/sessions/{}/draft", session_id());

    let response = app
        .clone()
        .oneshot(request("GET", &path, Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let draft = body_json(response).await;
    assert_eq!(draft["session_id"], json!(session_id().to_string()));
    assert_eq!(draft["text"], json!(""));
    assert_eq!(draft["updated_at"], Value::Null);

    let response = app
        .clone()
        .oneshot(request(
            "PUT",
            &path,
            Some(TOKEN),
            Some(json!({ "text": "  unfinished\nmessage  " })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let draft = body_json(response).await;
    assert_eq!(draft["text"], json!("  unfinished\nmessage  "));
    assert!(draft["updated_at"].is_string());

    let response = app
        .clone()
        .oneshot(request("GET", &path, Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(
        body_json(response).await["text"],
        json!("  unfinished\nmessage  ")
    );

    let response = app
        .clone()
        .oneshot(request("GET", "/me/export", Some(TOKEN), None))
        .await
        .unwrap();
    let exported = body_json(response).await;
    assert_eq!(exported["drafts"].as_array().unwrap().len(), 1);
    assert_eq!(
        exported["drafts"][0]["text"],
        json!("  unfinished\nmessage  ")
    );

    let response = app
        .clone()
        .oneshot(request(
            "PUT",
            &path,
            Some(TOKEN),
            Some(json!({ "text": "" })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let draft = body_json(response).await;
    assert_eq!(draft["text"], json!(""));
    assert_eq!(draft["updated_at"], Value::Null);
}

#[tokio::test]
async fn session_drafts_validate_length_nul_and_write_access() {
    let app = router(
        Role::Member,
        MockBackend::default().with_session(session_id()),
    );
    let path = format!("/sessions/{}/draft", session_id());

    let response = app
        .clone()
        .oneshot(request(
            "PUT",
            &path,
            Some(TOKEN),
            Some(json!({ "text": "a".repeat(MAX_SESSION_DRAFT_CHARS + 1) })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("session_draft_too_long")
    );

    let response = app
        .clone()
        .oneshot(request(
            "PUT",
            &path,
            Some(TOKEN),
            Some(json!({ "text": "bad\u{0000}text" })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("invalid_session_draft")
    );

    let missing = app
        .clone()
        .oneshot(request(
            "GET",
            "/sessions/00000000-0000-0000-0000-000000000099/draft",
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);

    let viewer = router(
        Role::Viewer,
        MockBackend::default().with_session(session_id()),
    );
    let response = viewer
        .oneshot(request(
            "PUT",
            &path,
            Some(TOKEN),
            Some(json!({ "text": "viewer draft" })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn the_session_list_honours_the_project_and_archived_filters() {
    let in_project = SessionView {
        id: SessionId::new(Uuid::from_u128(0x21)),
        title: "in project".to_owned(),
        pinned: false,
        archived: false,
        temporary: false,
        group_chat: false,
        project_id: Some(project_id()),
        created_at: timestamp(),
        updated_at: timestamp(),
    };
    let archived = SessionView {
        id: SessionId::new(Uuid::from_u128(0x22)),
        title: "archived".to_owned(),
        pinned: false,
        archived: true,
        temporary: false,
        group_chat: false,
        project_id: Some(project_id()),
        created_at: timestamp(),
        updated_at: timestamp(),
    };
    let app = router(
        Role::Viewer,
        MockBackend::default()
            .with_session_view(in_project)
            .with_session_view(archived),
    );

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/sessions?project_id={}", project_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    let sessions = body_json(response).await;
    assert_eq!(sessions.as_array().unwrap().len(), 1);
    assert_eq!(sessions[0]["title"], json!("in project"));

    let response = app
        .oneshot(request(
            "GET",
            &format!("/sessions?project_id={}&archived=true", project_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    let sessions = body_json(response).await;
    assert_eq!(sessions.as_array().unwrap().len(), 1);
    assert_eq!(sessions[0]["title"], json!("archived"));
}

#[tokio::test]
async fn sessions_can_be_searched_and_deleted() {
    let app = router(
        Role::Member,
        MockBackend::default().with_session(session_id()),
    );

    let response = app
        .clone()
        .oneshot(request("GET", "/sessions/search?q=SEE", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let sessions = body_json(response).await;
    assert_eq!(sessions.as_array().unwrap().len(), 1);
    assert_eq!(sessions[0]["id"], json!(session_id().to_string()));

    let response = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/sessions/{}", session_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);

    let response = app
        .oneshot(request(
            "DELETE",
            &format!("/sessions/{}", session_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn bulk_session_actions_validate_scope_and_update_or_delete_chats() {
    let app = router(
        Role::Member,
        MockBackend::default().with_session(session_id()),
    );

    for body in [
        json!({"action": "archive", "all": true, "session_ids": [session_id()]}),
        json!({"action": "archive"}),
        json!({"action": "pin", "all": true}),
        json!({"action": "delete", "all": true}),
        json!({"action": "move", "session_ids": [session_id()]}),
        json!({
            "action": "archive",
            "session_ids": [session_id()],
            "target_project_id": null
        }),
    ] {
        let response = app
            .clone()
            .oneshot(request("POST", "/sessions/bulk", Some(TOKEN), Some(body)))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/sessions/bulk",
            Some(TOKEN),
            Some(json!({
                "action": "pin",
                "session_ids": [session_id(), session_id()]
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await["affected"], json!(1));

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/sessions/bulk",
            Some(TOKEN),
            Some(json!({"action": "archive", "all": true})),
        ))
        .await
        .unwrap();
    assert_eq!(body_json(response).await["affected"], json!(1));
    let response = app
        .clone()
        .oneshot(request("GET", "/sessions?archived=true", Some(TOKEN), None))
        .await
        .unwrap();
    let archived = body_json(response).await;
    assert_eq!(archived.as_array().unwrap().len(), 1);
    assert_eq!(archived[0]["archived"], json!(true));
    assert_eq!(archived[0]["pinned"], json!(true));

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/sessions/bulk",
            Some(TOKEN),
            Some(json!({"action": "unarchive", "all": true})),
        ))
        .await
        .unwrap();
    assert_eq!(body_json(response).await["affected"], json!(1));

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/sessions/bulk",
            Some(TOKEN),
            Some(json!({
                "action": "delete",
                "all": true,
                "confirm": "DELETE_ALL"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(body_json(response).await["affected"], json!(1));
    let response = app
        .oneshot(request("GET", "/sessions", Some(TOKEN), None))
        .await
        .unwrap();
    assert!(body_json(response).await.as_array().unwrap().is_empty());
}

#[tokio::test]
async fn bulk_move_moves_detaches_and_filters_by_source_project() {
    let source_project = ProjectId::new(Uuid::from_u128(0x301));
    let other_project = ProjectId::new(Uuid::from_u128(0x302));
    let target_project = project_id();
    let other_session_id = SessionId::new(Uuid::from_u128(0x311));
    let backend = MockBackend::default()
        .with_session_view(SessionView {
            id: session_id(),
            title: "source".to_owned(),
            pinned: false,
            archived: false,
            temporary: false,
            group_chat: false,
            project_id: Some(source_project),
            created_at: timestamp(),
            updated_at: timestamp(),
        })
        .with_session_view(SessionView {
            id: other_session_id,
            title: "other".to_owned(),
            pinned: false,
            archived: false,
            temporary: false,
            group_chat: false,
            project_id: Some(other_project),
            created_at: timestamp(),
            updated_at: timestamp(),
        })
        .with_project(source_project, "Source")
        .with_project(other_project, "Other")
        .with_project(target_project, "Target");
    let app = router(Role::Member, backend);

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/sessions/bulk",
            Some(TOKEN),
            Some(json!({
                "action": "move",
                "session_ids": [session_id(), session_id()],
                "target_project_id": target_project
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let result = body_json(response).await;
    assert_eq!(result["action"], json!("move"));
    assert_eq!(result["affected"], json!(1));

    let response = app
        .clone()
        .oneshot(request("GET", "/sessions", Some(TOKEN), None))
        .await
        .unwrap();
    let sessions = body_json(response).await;
    assert_eq!(
        sessions
            .as_array()
            .unwrap()
            .iter()
            .find(|session| session["id"] == json!(session_id().to_string()))
            .unwrap()["project_id"],
        json!(target_project.to_string())
    );

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/sessions/bulk",
            Some(TOKEN),
            Some(json!({
                "action": "move",
                "session_ids": [session_id()],
                "target_project_id": null
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let sessions = body_json(
        app.clone()
            .oneshot(request("GET", "/sessions", Some(TOKEN), None))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(
        sessions
            .as_array()
            .unwrap()
            .iter()
            .find(|session| session["id"] == json!(session_id().to_string()))
            .unwrap()["project_id"],
        Value::Null
    );

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/sessions/bulk",
            Some(TOKEN),
            Some(json!({
                "action": "move",
                "session_ids": [session_id()],
                "target_project_id": source_project
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/sessions/bulk",
            Some(TOKEN),
            Some(json!({
                "action": "move",
                "all": true,
                "project_id": source_project,
                "target_project_id": target_project
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await["affected"], json!(1));

    let response = app
        .clone()
        .oneshot(request("GET", "/sessions", Some(TOKEN), None))
        .await
        .unwrap();
    let sessions = body_json(response).await;
    let moved = sessions
        .as_array()
        .unwrap()
        .iter()
        .find(|session| session["id"] == json!(session_id().to_string()))
        .unwrap();
    assert_eq!(moved["project_id"], json!(target_project.to_string()));
    let untouched = sessions
        .as_array()
        .unwrap()
        .iter()
        .find(|session| session["id"] == json!(other_session_id.to_string()))
        .unwrap();
    assert_eq!(untouched["project_id"], json!(other_project.to_string()));

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/sessions/bulk",
            Some(TOKEN),
            Some(json!({
                "action": "move",
                "session_ids": [session_id()],
                "target_project_id": Uuid::from_u128(0x399)
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    let response = app
        .oneshot(request(
            "POST",
            "/sessions/bulk",
            Some(TOKEN),
            Some(json!({
                "action": "move",
                "session_ids": [Uuid::from_u128(0x398)],
                "target_project_id": target_project
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn session_messages_are_restored_in_chronological_order() {
    let messages = vec![
        Message {
            id: MessageId::new(Uuid::from_u128(0x101)),
            session_id: session_id(),
            role: lanting_types::Role::User,
            parts: vec![Part::Text {
                text: "hello".to_owned(),
            }],
            run_id: Some(run_id()),
            created_at: timestamp(),
        },
        Message {
            id: MessageId::new(Uuid::from_u128(0x102)),
            session_id: session_id(),
            role: lanting_types::Role::Assistant,
            parts: vec![Part::Text {
                text: "hi there".to_owned(),
            }],
            run_id: Some(run_id()),
            created_at: timestamp(),
        },
    ];
    let app = router(
        Role::Viewer,
        MockBackend::default()
            .with_session(session_id())
            .with_messages(messages),
    );

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/sessions/{}/messages?limit=10", session_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let restored = body_json(response).await;
    assert_eq!(restored.as_array().unwrap().len(), 2);
    assert_eq!(restored[0]["role"], json!("user"));
    assert_eq!(restored[0]["parts"][0]["type"], json!("text"));
    assert_eq!(restored[0]["parts"][0]["text"], json!("hello"));
    assert_eq!(restored[1]["role"], json!("assistant"));
    assert_eq!(restored[1]["parts"][0]["text"], json!("hi there"));

    let response = app
        .oneshot(request(
            "GET",
            &format!("/sessions/{}/messages?limit=1", session_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let limited = body_json(response).await;
    assert_eq!(limited.as_array().unwrap().len(), 1);
    assert_eq!(limited[0]["role"], json!("assistant"));
}

#[tokio::test]
async fn session_turns_count_only_user_messages_and_paginate_with_stable_numbers() {
    let first = MessageId::new(Uuid::from_u128(0x111));
    let second = MessageId::new(Uuid::from_u128(0x113));
    let messages = vec![
        Message {
            id: first,
            session_id: session_id(),
            role: lanting_types::Role::User,
            parts: vec![Part::Text {
                text: "first question".to_owned(),
            }],
            run_id: None,
            created_at: timestamp(),
        },
        Message {
            id: MessageId::new(Uuid::from_u128(0x112)),
            session_id: session_id(),
            role: lanting_types::Role::Assistant,
            parts: vec![Part::Text {
                text: "first answer".to_owned(),
            }],
            run_id: None,
            created_at: timestamp() + ChronoDuration::seconds(1),
        },
        Message {
            id: second,
            session_id: session_id(),
            role: lanting_types::Role::User,
            parts: vec![Part::Text {
                text: "second question".to_owned(),
            }],
            run_id: None,
            created_at: timestamp() + ChronoDuration::seconds(2),
        },
        Message {
            id: MessageId::new(Uuid::from_u128(0x114)),
            session_id: session_id(),
            role: lanting_types::Role::Tool,
            parts: vec![Part::Text {
                text: "tool output".to_owned(),
            }],
            run_id: None,
            created_at: timestamp() + ChronoDuration::seconds(3),
        },
    ];
    let app = router(
        Role::Viewer,
        MockBackend::default()
            .with_session(session_id())
            .with_messages(messages),
    );

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/sessions/{}/turns?limit=1", session_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let latest = body_json(response).await;
    assert_eq!(latest["total"], json!(2));
    assert_eq!(latest["turns"].as_array().unwrap().len(), 1);
    assert_eq!(latest["turns"][0]["number"], json!(2));
    assert_eq!(latest["turns"][0]["message_id"], json!(second.to_string()));
    assert_eq!(latest["turns"][0]["preview"], json!("second question"));

    let response = app
        .oneshot(request(
            "GET",
            &format!(
                "/sessions/{}/turns?limit=10&before={}",
                session_id(),
                second
            ),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let older = body_json(response).await;
    assert_eq!(older["total"], json!(2));
    assert_eq!(older["turns"].as_array().unwrap().len(), 1);
    assert_eq!(older["turns"][0]["number"], json!(1));
    assert_eq!(older["turns"][0]["message_id"], json!(first.to_string()));
}

#[tokio::test]
async fn composer_prediction_returns_a_suggestion_for_the_latest_assistant_turn() {
    let messages = vec![
        Message {
            id: MessageId::new(Uuid::from_u128(0x601)),
            session_id: session_id(),
            role: lanting_types::Role::User,
            parts: vec![Part::Text {
                text: "Help me choose a format".to_owned(),
            }],
            run_id: None,
            created_at: timestamp(),
        },
        Message {
            id: MessageId::new(Uuid::from_u128(0x602)),
            session_id: session_id(),
            role: lanting_types::Role::Assistant,
            parts: vec![Part::Text {
                text: "Do you want a table or a list?".to_owned(),
            }],
            run_id: None,
            created_at: timestamp(),
        },
    ];
    let app = router(
        Role::Viewer,
        MockBackend::default()
            .with_session(session_id())
            .with_messages(messages),
    );
    let response = app
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/prediction", session_id()),
            Some(TOKEN),
            Some(json!({"model": "mock-model"})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let prediction = body_json(response).await;
    assert_eq!(prediction["model"], json!("mock-model"));
    assert_eq!(prediction["suggestion"], json!("I can answer that"));
}

#[tokio::test]
async fn composer_prediction_is_empty_when_the_latest_turn_is_the_user() {
    let messages = vec![Message {
        id: MessageId::new(Uuid::from_u128(0x603)),
        session_id: session_id(),
        role: lanting_types::Role::User,
        parts: vec![Part::Text {
            text: "Still waiting".to_owned(),
        }],
        run_id: None,
        created_at: timestamp(),
    }];
    let app = router(
        Role::Viewer,
        MockBackend::default()
            .with_session(session_id())
            .with_messages(messages),
    );
    let response = app
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/prediction", session_id()),
            Some(TOKEN),
            Some(json!({})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let prediction = body_json(response).await;
    assert_eq!(prediction["suggestion"], Value::Null);
    assert_eq!(prediction["model"], json!(DEFAULT_MODEL));
}

#[tokio::test]
async fn session_messages_support_loading_older_pages() {
    let messages = (1u128..=5)
        .map(|index| Message {
            id: MessageId::new(Uuid::from_u128(0x500 + index)),
            session_id: session_id(),
            role: if index % 2 == 0 {
                lanting_types::Role::Assistant
            } else {
                lanting_types::Role::User
            },
            parts: vec![Part::Text {
                text: format!("message {index}"),
            }],
            run_id: None,
            created_at: timestamp(),
        })
        .collect();
    let app = router(
        Role::Viewer,
        MockBackend::default()
            .with_session(session_id())
            .with_messages(messages),
    );

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/sessions/{}/messages?limit=2", session_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let latest = body_json(response).await;
    let latest_ids: Vec<String> = latest
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        latest_ids,
        vec![
            MessageId::new(Uuid::from_u128(0x504)).to_string(),
            MessageId::new(Uuid::from_u128(0x505)).to_string(),
        ]
    );

    let anchor = MessageId::new(Uuid::from_u128(0x504));
    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!(
                "/sessions/{}/messages?limit=2&before={anchor}",
                session_id()
            ),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let older = body_json(response).await;
    let older_ids: Vec<String> = older
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        older_ids,
        vec![
            MessageId::new(Uuid::from_u128(0x502)).to_string(),
            MessageId::new(Uuid::from_u128(0x503)).to_string(),
        ]
    );

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!(
                "/sessions/{}/messages?limit=2&before={}",
                session_id(),
                MessageId::new(Uuid::from_u128(0x502))
            ),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    let first = body_json(response).await;
    assert_eq!(
        first[0]["id"],
        json!(MessageId::new(Uuid::from_u128(0x501)).to_string())
    );

    let response = app
        .oneshot(request(
            "GET",
            &format!(
                "/sessions/{}/messages?before={}",
                session_id(),
                MessageId::new(Uuid::from_u128(0x999))
            ),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_session_search_honours_the_project_and_archived_filters() {
    let in_project = SessionView {
        id: SessionId::new(Uuid::from_u128(0x31)),
        title: "report in project".to_owned(),
        pinned: false,
        archived: false,
        temporary: false,
        group_chat: false,
        project_id: Some(project_id()),
        created_at: timestamp(),
        updated_at: timestamp(),
    };
    let no_project = SessionView {
        id: SessionId::new(Uuid::from_u128(0x32)),
        title: "report elsewhere".to_owned(),
        pinned: false,
        archived: false,
        temporary: false,
        group_chat: false,
        project_id: None,
        created_at: timestamp(),
        updated_at: timestamp(),
    };
    let archived = SessionView {
        id: SessionId::new(Uuid::from_u128(0x33)),
        title: "report archived".to_owned(),
        pinned: false,
        archived: true,
        temporary: false,
        group_chat: false,
        project_id: Some(project_id()),
        created_at: timestamp(),
        updated_at: timestamp(),
    };
    let app = router(
        Role::Viewer,
        MockBackend::default()
            .with_session_view(in_project)
            .with_session_view(no_project)
            .with_session_view(archived),
    );

    // Archived sessions are hidden unless asked for, like `GET /sessions`.
    let response = app
        .clone()
        .oneshot(request(
            "GET",
            "/sessions/search?q=report",
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let sessions = body_json(response).await;
    assert_eq!(sessions.as_array().unwrap().len(), 2);
    assert!(
        !sessions
            .as_array()
            .unwrap()
            .iter()
            .any(|session| session["title"] == json!("report archived"))
    );

    // `project_id` narrows the search to the current project.
    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/sessions/search?q=report&project_id={}", project_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    let sessions = body_json(response).await;
    assert_eq!(sessions.as_array().unwrap().len(), 1);
    assert_eq!(sessions[0]["title"], json!("report in project"));

    // `archived=true` searches the archive instead.
    let response = app
        .clone()
        .oneshot(request(
            "GET",
            "/sessions/search?q=report&archived=true",
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    let sessions = body_json(response).await;
    assert_eq!(sessions.as_array().unwrap().len(), 1);
    assert_eq!(sessions[0]["title"], json!("report archived"));

    // Both filters combine.
    let response = app
        .oneshot(request(
            "GET",
            &format!(
                "/sessions/search?q=report&project_id={}&archived=true",
                project_id()
            ),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    let sessions = body_json(response).await;
    assert_eq!(sessions.as_array().unwrap().len(), 1);
    assert_eq!(sessions[0]["title"], json!("report archived"));
}

#[tokio::test]
async fn a_viewer_may_not_patch_or_delete_a_session() {
    let app = router(
        Role::Viewer,
        MockBackend::default().with_session(session_id()),
    );

    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            &format!("/sessions/{}", session_id()),
            Some(TOKEN),
            Some(json!({ "pinned": true })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let response = app
        .oneshot(request(
            "DELETE",
            &format!("/sessions/{}", session_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

// ---------------------------------------------------------------------------
// Models and usage
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_model_catalogue_is_served() {
    let app = router(Role::Owner, MockBackend::default());
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/credentials",
            Some(TOKEN),
            Some(json!({"provider": "openai", "api_key": "test-key"})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);

    let response = app
        .oneshot(request("GET", "/models", Some(TOKEN), None))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let models = body_json(response).await;
    let models = models.as_array().expect("a JSON array of models");
    assert!(!models.is_empty(), "the catalogue must not be empty");
    for model in models {
        assert!(model["id"].is_string());
        assert!(model["provider"].is_string());
        assert!(model["display_name"].is_string());
        assert!(model["capabilities"].is_object());
        assert!(
            model["selector"]
                .as_str()
                .is_some_and(|value| value.starts_with("credential:"))
        );
    }
}

#[tokio::test]
async fn the_supported_provider_catalogue_is_served() {
    let app = router(Role::Viewer, MockBackend::default());
    let response = app
        .oneshot(request("GET", "/providers", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let providers = body_json(response).await;
    let ids: Vec<_> = providers
        .as_array()
        .unwrap()
        .iter()
        .map(|provider| provider["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["openai", "anthropic", "gemini", "openai-compat"]);
    assert_eq!(providers[0]["name"], json!("OpenAI"));
    assert_eq!(providers[3]["name"], json!("OpenAI-compatible"));
}

#[tokio::test]
async fn model_catalogue_all_query_returns_models_outside_the_allowlist() {
    let app = router(Role::Owner, MockBackend::default());
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/credentials",
            Some(TOKEN),
            Some(json!({"provider": "openai", "api_key": "test-key"})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let openai_gpt_4o = format!("credential:{}:gpt-4o", credential_id());
    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            "/space/settings",
            Some(TOKEN),
            Some(json!({"allowed_models": [openai_gpt_4o]})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let response = app
        .oneshot(request("GET", "/models?all=true", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let models = body_json(response).await;
    assert!(models.as_array().unwrap().len() > 1);
}

#[tokio::test]
async fn model_config_routes_validate_scope_and_token() {
    let app = router(Role::Owner, MockBackend::default());
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/model-configs",
            Some(TOKEN),
            Some(json!({
                "scope": "invalid",
                "name": "Team gateway",
                "base_url": "https://models.example.invalid/v1",
                "token": "secret",
                "models": []
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let response = app
        .oneshot(request(
            "POST",
            "/model-configs",
            Some(TOKEN),
            Some(json!({
                "scope": "personal",
                "name": "Personal gateway",
                "base_url": "https://models.example.invalid/v1",
                "models": []
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn import_scan_rejects_unknown_sources() {
    let app = router(Role::Owner, MockBackend::default());
    let response = app
        .oneshot(request(
            "POST",
            "/imports/scan",
            Some(TOKEN),
            Some(json!({"source": "unknown-agent"})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn the_usage_endpoint_returns_the_totals() {
    let app = router(
        Role::Viewer,
        MockBackend::default().with_usage(UsageView {
            input_tokens: 120,
            output_tokens: 30,
            runs: 3,
        }),
    );

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            "/usage?from=2023-11-14T00:00:00Z&to=2023-11-15T00:00:00Z",
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        body_json(response).await,
        json!({ "input_tokens": 120, "output_tokens": 30, "runs": 3 })
    );

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            "/usage/breakdown?from=2023-11-14T00:00:00Z&to=2023-11-15T00:00:00Z",
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let breakdown = body_json(response).await;
    assert_eq!(breakdown["total"]["runs"], json!(3));
    assert_eq!(breakdown["by_model"][0]["model"], json!("gpt-4o"));
    assert_eq!(breakdown["by_day"][0]["date"], json!("2026-01-01"));
    assert_eq!(breakdown["by_member"][0]["display_name"], json!("Owner"));

    // No query parameters defaults to the current UTC day.
    let response = app
        .clone()
        .oneshot(request("GET", "/usage", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    // A malformed timestamp or an inverted window is a 400.
    let response = app
        .clone()
        .oneshot(request("GET", "/usage?from=yesterday", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("invalid_timestamp")
    );

    let response = app
        .oneshot(request(
            "GET",
            "/usage?from=2023-11-15T00:00:00Z&to=2023-11-14T00:00:00Z",
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(response).await["code"], json!("invalid_range"));
}

// ---------------------------------------------------------------------------
// Credentials (BYOK)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn credentials_are_created_redacted_listed_and_revoked() {
    let app = router(Role::Owner, MockBackend::default());

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/credentials",
            Some(TOKEN),
            Some(json!({
                "provider": "openai",
                "base_url": "https://gateway.example.invalid/v1",
                "label": "  team key  ",
                "api_key": "placeholder-api-key-not-a-secret"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let body = body_json(response).await;
    assert_eq!(body["id"], json!(credential_id().to_string()));
    assert_eq!(body["provider"], json!("openai"));
    assert_eq!(
        body["base_url"],
        json!("https://gateway.example.invalid/v1")
    );
    assert_eq!(body["label"], json!("team key"));
    assert!(body["created_at"].is_string());
    // The plaintext key is never echoed.
    assert!(!body.to_string().contains("placeholder-api-key"));
    assert!(!body.as_object().unwrap().contains_key("api_key"));

    let response = app
        .clone()
        .oneshot(request("GET", "/credentials", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let credentials = body_json(response).await;
    assert_eq!(credentials.as_array().unwrap().len(), 1);
    assert!(!credentials.to_string().contains("placeholder-api-key"));

    let response = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/credentials/{}", credential_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);

    // Revoking keeps the row (`revoked_at` is stamped, see
    // `crates/store/src/credentials.rs`), so it disappears from the list and a
    // second DELETE is still a 204 instead of a 404.
    let response = app
        .clone()
        .oneshot(request("GET", "/credentials", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(body_json(response).await.as_array().unwrap().is_empty());

    let response = app
        .oneshot(request(
            "DELETE",
            &format!("/credentials/{}", credential_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn credentials_require_a_supported_provider_and_store_aliases_canonically() {
    let app = router(Role::Owner, MockBackend::default());
    let unsupported = app
        .clone()
        .oneshot(request(
            "POST",
            "/credentials",
            Some(TOKEN),
            Some(json!({
                "provider": "unknown-provider",
                "label": "x",
                "api_key": "placeholder-api-key"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(unsupported.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(unsupported).await["code"],
        json!("unsupported_provider")
    );

    let alias = app
        .oneshot(request(
            "POST",
            "/credentials",
            Some(TOKEN),
            Some(json!({
                "provider": "Claude",
                "label": "team",
                "api_key": "placeholder-api-key"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(alias.status(), StatusCode::CREATED);
    assert_eq!(body_json(alias).await["provider"], json!("anthropic"));
}

#[tokio::test]
async fn an_empty_credential_is_400() {
    let app = router(Role::Owner, MockBackend::default());

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/credentials",
            Some(TOKEN),
            Some(json!({ "provider": "openai", "label": "x", "api_key": "  " })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("invalid_credential")
    );

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/credentials",
            Some(TOKEN),
            Some(json!({ "provider": "  ", "label": "x", "api_key": "placeholder-api-key" })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn byok_is_disabled_without_a_master_key() {
    let app = router(Role::Owner, MockBackend::default().without_byok());

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/credentials",
            Some(TOKEN),
            Some(json!({ "provider": "openai", "label": "x", "api_key": "placeholder-api-key" })),
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body_json(response).await["code"], json!("byok_disabled"));
    let response = app
        .oneshot(request(
            "PUT",
            "/me/environment-secrets/API_KEY",
            Some(TOKEN),
            Some(json!({ "value": "placeholder-secret" })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        body_json(response).await["code"],
        json!("secret_vault_disabled")
    );
}

#[tokio::test]
async fn credentials_are_admin_only() {
    let app = router(Role::Member, MockBackend::default());

    let response = app
        .clone()
        .oneshot(request("GET", "/credentials", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let response = app
        .oneshot(request(
            "POST",
            "/credentials",
            Some(TOKEN),
            Some(json!({ "provider": "openai", "label": "x", "api_key": "placeholder-api-key" })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

// ---------------------------------------------------------------------------
// Daily run quota
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_daily_quota_refuses_a_run_with_429() {
    let app = build_router(state_with_quota(
        Role::Owner,
        MockBackend::default().with_runs_today(2),
        Quota::new(2),
    ));
    let session = session_id();

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{session}/runs"),
            Some(TOKEN),
            Some(json!({ "input": { "type": "text", "text": "hello" } })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    let body = body_json(response).await;
    assert_eq!(body["code"], json!("quota_exceeded"));
    assert!(body["message"].as_str().unwrap().contains("quota"));

    // One run below the limit still passes.
    let app = build_router(state_with_quota(
        Role::Owner,
        MockBackend::default().with_runs_today(1),
        Quota::new(2),
    ));
    let response = app
        .oneshot(request(
            "POST",
            &format!("/sessions/{session}/runs"),
            Some(TOKEN),
            Some(json!({ "input": { "type": "text", "text": "hello" } })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
}

#[tokio::test]
async fn the_default_quota_is_unlimited() {
    // No quota configured: even a large usage count does not block a run.
    let app = router(
        Role::Owner,
        MockBackend::default().with_runs_today(1_000_000),
    );
    let session = session_id();

    let response = app
        .oneshot(request(
            "POST",
            &format!("/sessions/{session}/runs"),
            Some(TOKEN),
            Some(json!({ "input": { "type": "text", "text": "hello" } })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
}

#[tokio::test]
async fn space_run_quota_overrides_and_clears_the_deployment_default() {
    let app = build_router(state_with_quota(
        Role::Owner,
        MockBackend::default()
            .with_session(session_id())
            .with_runs_today(2),
        Quota::new(10),
    ));
    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            "/space/settings",
            Some(TOKEN),
            Some(json!({"run_quota_per_day": 2})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await["run_quota_per_day"], json!(2));

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/runs", session_id()),
            Some(TOKEN),
            Some(json!({"input": {"type": "text", "text": "hello"}})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body_json(response).await["code"], json!("quota_exceeded"));

    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            "/space/settings",
            Some(TOKEN),
            Some(json!({"run_quota_per_day": null})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(body_json(response).await["run_quota_per_day"].is_null());

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/runs", session_id()),
            Some(TOKEN),
            Some(json!({"input": {"type": "text", "text": "hello"}})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);

    let response = app
        .oneshot(request(
            "PATCH",
            "/space/settings",
            Some(TOKEN),
            Some(json!({"run_quota_per_day": 0})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("invalid_run_quota_per_day")
    );
}

#[tokio::test]
async fn member_run_quota_blocks_the_exhausted_member_and_can_be_cleared() {
    let member = UserId::new(Uuid::from_u128(0x0e));
    let app = build_router(state_with_quota(
        Role::Owner,
        MockBackend::default()
            .with_session(session_id())
            .with_user_runs_today(member, 2),
        Quota::new(10),
    ));
    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            "/space/settings",
            Some(TOKEN),
            Some(json!({"member_run_quota_per_day": 2})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        body_json(response).await["member_run_quota_per_day"],
        json!(2)
    );
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/runs", session_id()),
            Some(TOKEN),
            Some(json!({"input": {"type": "text", "text": "hello"}})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        body_json(response).await["code"],
        json!("member_quota_exceeded")
    );
    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            "/space/settings",
            Some(TOKEN),
            Some(json!({"member_run_quota_per_day": null})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(body_json(response).await["member_run_quota_per_day"].is_null());
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/runs", session_id()),
            Some(TOKEN),
            Some(json!({"input": {"type": "text", "text": "hello"}})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let response = app
        .oneshot(request(
            "PATCH",
            "/space/settings",
            Some(TOKEN),
            Some(json!({"member_run_quota_per_day": 0})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("invalid_member_run_quota_per_day")
    );
}

// ---------------------------------------------------------------------------
// Knowledge: collections, documents, hybrid search
// ---------------------------------------------------------------------------

fn hit() -> SearchHitView {
    SearchHitView {
        chunk_id: chunk_id(),
        document_id: document_id(),
        document_name: "handbook.md".to_owned(),
        content: "lanting keeps run events in postgres".to_owned(),
        page: Some(2),
        char_offset: 128,
        score: 0.5,
    }
}

#[tokio::test]
async fn collections_round_trip() {
    let app = router(Role::Member, MockBackend::default());

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/collections",
            Some(TOKEN),
            Some(json!({ "name": "  Handbook  " })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let created = body_json(response).await;
    assert_eq!(created["id"], json!(collection_id().to_string()));
    assert_eq!(created["name"], json!("Handbook"));
    assert!(created["created_at"].is_string());

    let response = app
        .clone()
        .oneshot(request("GET", "/collections", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let collections = body_json(response).await;
    assert_eq!(collections.as_array().unwrap().len(), 1);
    assert_eq!(collections[0]["name"], json!("Handbook"));

    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            &format!("/collections/{}", collection_id()),
            Some(TOKEN),
            Some(json!({ "name": "  Renamed  " })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await["name"], json!("Renamed"));

    let response = app
        .clone()
        .oneshot(request("GET", "/collections", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(body_json(response).await[0]["name"], json!("Renamed"));

    let response = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/collections/{}", collection_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);

    // Deleting it again is a 404, exactly like the storage layer reports it.
    let response = app
        .oneshot(request(
            "DELETE",
            &format!("/collections/{}", collection_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn session_messages_can_be_exported_as_markdown_or_json() {
    let messages = vec![
        Message {
            id: MessageId::new(Uuid::from_u128(0x201)),
            session_id: session_id(),
            role: lanting_types::Role::User,
            parts: vec![Part::Text {
                text: "hello".to_owned(),
            }],
            run_id: None,
            created_at: timestamp(),
        },
        Message {
            id: MessageId::new(Uuid::from_u128(0x202)),
            session_id: session_id(),
            role: lanting_types::Role::Assistant,
            parts: vec![
                Part::ToolCall {
                    id: "call-1".to_owned(),
                    name: "computer_exec".to_owned(),
                    args: json!({"command": "pwd"}),
                },
                Part::ToolResult {
                    id: "call-1".to_owned(),
                    content: "/workspace".to_owned(),
                    is_error: false,
                },
                Part::Text {
                    text: "done".to_owned(),
                },
            ],
            run_id: None,
            created_at: timestamp(),
        },
    ];
    let app = router(
        Role::Viewer,
        MockBackend::default()
            .with_session(session_id())
            .with_messages(messages),
    );

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/sessions/{}/export?format=markdown", session_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        response
            .headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("text/markdown")
    );
    assert!(
        response
            .headers()
            .get("content-disposition")
            .unwrap()
            .to_str()
            .unwrap()
            .contains(".md")
    );
    let markdown = body_text(response).await;
    assert!(markdown.contains("# seeded"));
    assert!(markdown.contains("hello"));
    assert!(markdown.contains("tool.call"));
    assert!(markdown.contains("/workspace"));
    assert!(markdown.contains("done"));

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/sessions/{}/export?format=json", session_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let exported: Value = serde_json::from_str(&body_text(response).await).unwrap();
    assert_eq!(exported["session"]["id"], json!(session_id().to_string()));
    assert_eq!(exported["messages"].as_array().unwrap().len(), 2);

    let response = app
        .oneshot(request(
            "GET",
            &format!("/sessions/{}/export?format=pdf", session_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("invalid_export_format")
    );
}

#[tokio::test]
async fn session_pages_honour_limit_and_offset() {
    let sessions = [
        SessionId::new(Uuid::from_u128(0x301)),
        SessionId::new(Uuid::from_u128(0x302)),
        SessionId::new(Uuid::from_u128(0x303)),
    ];
    let mut backend = MockBackend::default();
    for (index, id) in sessions.into_iter().enumerate() {
        backend = backend.with_session_view(SessionView {
            id,
            title: format!("session-{index}"),
            pinned: false,
            archived: false,
            temporary: false,
            group_chat: false,
            project_id: None,
            created_at: timestamp(),
            updated_at: timestamp(),
        });
    }
    let app = router(Role::Viewer, backend);
    let response = app
        .oneshot(request(
            "GET",
            "/sessions?limit=2&offset=1",
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let page = body_json(response).await;
    assert_eq!(page.as_array().unwrap().len(), 2);
    assert_eq!(page[0]["title"], json!("session-1"));
    assert_eq!(page[1]["title"], json!("session-2"));
}

#[tokio::test]
async fn agent_builder_drafts_configuration_from_a_description() {
    let app = router(Role::Owner, MockBackend::default());
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/agent-builder/draft",
            Some(TOKEN),
            Some(json!({
                "description": "Help researchers find and summarize papers",
                "model": "openai:gpt-5-mini"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let draft = body_json(response).await;
    assert_eq!(draft["name"], json!("Paper Scout"));
    assert_eq!(
        draft["description"],
        json!("Help researchers find and summarize papers")
    );
    assert_eq!(draft["model"], json!("openai:gpt-5-mini"));
    assert_eq!(
        draft["conversation_starters"][0],
        json!("Find recent papers")
    );

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/agent-builder/draft",
            Some(TOKEN),
            Some(json!({"description": "   "})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("invalid_agent_builder_input")
    );

    let viewer = router(Role::Viewer, MockBackend::default());
    let response = viewer
        .oneshot(request(
            "POST",
            "/agent-builder/draft",
            Some(TOKEN),
            Some(json!({"description": "Research helper"})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn agents_can_be_created_updated_and_deleted() {
    let app = router(Role::Owner, MockBackend::default());
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/agents",
            Some(TOKEN),
            Some(json!({
                "role": "Research analyst",
                "name": "researcher",
                "description": "Research helper",
                "model": "mock-model",
                "system_prompt": "be concise",
                "tools": ["search_knowledge"],
                "mcp_server_ids": ["00000000-0000-0000-0000-0000000000a1"],
                "conversation_starters": ["Summarize the latest report"],
                "visibility": "private",
                "actions": [{
                    "name": "lookupUser",
                    "description": "Look up a user",
                    "method": "get",
                    "url": "https://api.example.invalid/users/{id}",
                    "parameters": [{
                        "name": "id",
                        "location": "path",
                        "required": true,
                        "schema": {"type": "string"}
                    }],
                    "auth_type": "bearer",
                    "auth_secret": "placeholder-secret"
                }]
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let created = body_json(response).await;
    let id = created["id"].as_str().unwrap().to_owned();
    assert_eq!(created["description"], "Research helper");
    assert_eq!(created["role"], json!("Research analyst"));
    assert_eq!(created["visibility"], json!("private"));
    assert_eq!(
        created["mcp_server_ids"],
        json!(["00000000-0000-0000-0000-0000000000a1"])
    );
    assert_eq!(created["version"], 1);
    assert_eq!(
        created["conversation_starters"][0],
        "Summarize the latest report"
    );
    assert_eq!(created["actions"][0]["method"], json!("GET"));
    assert_eq!(created["actions"][0]["has_auth_secret"], json!(true));
    assert!(created["actions"][0].get("auth_secret").is_none());

    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            &format!("/agents/{id}"),
            Some(TOKEN),
            Some(json!({
                "role": "Data analyst",
                "name": "analyst",
                "description": "Data analysis helper",
                "model": "gpt-4o",
                "tools": ["search_knowledge", "computer_exec"],
                "mcp_server_ids": ["00000000-0000-0000-0000-0000000000a2"],
                "conversation_starters": ["Analyze this dataset", "Compare these files"],
                "enabled": false,
                "visibility": "team"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let updated = body_json(response).await;
    assert_eq!(updated["name"], json!("analyst"));
    assert_eq!(updated["role"], json!("Data analyst"));
    assert_eq!(updated["visibility"], json!("team"));
    assert_eq!(
        updated["mcp_server_ids"],
        json!(["00000000-0000-0000-0000-0000000000a2"])
    );
    assert_eq!(updated["model"], json!("gpt-4o"));
    assert_eq!(updated["tools"].as_array().unwrap().len(), 2);
    assert_eq!(updated["version"], 2);
    assert_eq!(updated["description"], "Data analysis helper");
    assert_eq!(
        updated["conversation_starters"].as_array().unwrap().len(),
        2
    );
    assert_eq!(updated["enabled"], json!(false));

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/agents/{id}/versions"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    let history = body_json(response).await;
    assert_eq!(history.as_array().unwrap().len(), 2);
    assert_eq!(history[0]["version"], 2);
    assert_eq!(history[0]["actions"][0]["name"], json!("lookupUser"));

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/agents/{id}/versions/1/restore"),
            Some(TOKEN),
            Some(json!({})),
        ))
        .await
        .unwrap();
    let restored = body_json(response).await;
    assert_eq!(restored["name"], "researcher");
    assert_eq!(restored["description"], "Research helper");
    assert_eq!(restored["role"], json!("Research analyst"));
    assert_eq!(restored["visibility"], json!("team"));
    assert_eq!(
        restored["mcp_server_ids"],
        json!(["00000000-0000-0000-0000-0000000000a1"])
    );
    assert_eq!(restored["version"], 3);
    assert_eq!(restored["actions"][0]["has_auth_secret"], json!(true));

    let response = app
        .clone()
        .oneshot(request("GET", "/agents", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(body_json(response).await[0]["name"], json!("researcher"));

    let response = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/agents/{id}"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);

    let response = app
        .oneshot(request("GET", "/agents", Some(TOKEN), None))
        .await
        .unwrap();
    assert!(body_json(response).await.as_array().unwrap().is_empty());
}

#[tokio::test]
async fn agent_store_publish_search_install_and_unpublish_work() {
    let app = router(Role::Owner, MockBackend::default());
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/agents",
            Some(TOKEN),
            Some(json!({
                "name": "researcher",
                "description": "Finds and cites papers",
                "system_prompt": "private instructions",
                "model": "mock-model",
                "tools": ["search_knowledge"],
                "actions": [{
                    "name": "lookup",
                    "method": "GET",
                    "url": "https://api.example.invalid/lookup",
                    "auth_type": "bearer",
                    "auth_secret": "private-token"
                }]
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let agent = body_json(response).await;
    let agent_id = agent["id"].as_str().unwrap().to_owned();

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/agents/{agent_id}/store"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await, Value::Null);

    let response = app
        .clone()
        .oneshot(request(
            "PUT",
            &format!("/agents/{agent_id}/store"),
            Some(TOKEN),
            Some(json!({
                "category": "research",
                "tags": ["papers", "analysis"]
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let listing = body_json(response).await;
    assert_eq!(listing["name"], json!("researcher"));
    assert_eq!(listing["category"], json!("research"));
    assert_eq!(listing["tags"], json!(["papers", "analysis"]));
    assert_eq!(listing["published"], true);
    let listing_id = listing["id"].as_str().unwrap().to_owned();

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/agent-store/{listing_id}/public"),
            None,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.starts_with("text/html"))
    );
    let html = String::from_utf8(
        axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert!(html.contains("researcher"));
    assert!(html.contains("research"));
    assert!(!html.contains("private instructions"));

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/agent-store/{listing_id}/public.json"),
            None,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let public = body_json(response).await;
    assert_eq!(public["name"], json!("researcher"));
    assert_eq!(public["installed"], false);
    assert_eq!(public["favorited"], false);

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            "/agent-store?q=papers&category=research&sort=popular",
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let listed = body_json(response).await;
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["id"], json!(listing_id));
    assert_eq!(listed[0]["installed"], false);
    assert_eq!(listed[0]["favorited"], false);

    let response = app
        .clone()
        .oneshot(request(
            "PUT",
            &format!("/agent-store/{listing_id}/favorite"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await["favorited"], true);
    let response = app
        .clone()
        .oneshot(request(
            "GET",
            "/agent-store?favorites=true",
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    let favorites = body_json(response).await;
    assert_eq!(favorites.as_array().unwrap().len(), 1);
    assert_eq!(favorites[0]["favorited"], true);

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/agent-store/{listing_id}/install"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let installed = body_json(response).await;
    let installed_id = installed["id"].as_str().unwrap().to_owned();
    assert_eq!(installed["actions"][0]["has_auth_secret"], false);
    assert_eq!(installed["knowledge_collection_ids"], json!([]));

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/agent-store/{listing_id}"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    let detail = body_json(response).await;
    assert_eq!(detail["installed"], true);
    assert_eq!(detail["favorited"], true);
    assert_eq!(detail["install_count"], 1);

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/agent-store/{listing_id}/install"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(body_json(response).await["id"], json!(installed_id));

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/agents/{agent_id}/store/analytics?days=7"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let analytics = body_json(response).await;
    assert_eq!(analytics["listing_id"], json!(listing_id));
    assert_eq!(analytics["installs_total"], 1);
    assert_eq!(analytics["days"], 7);
    assert_eq!(analytics["daily"].as_array().unwrap().len(), 7);
    assert_eq!(
        analytics["daily"]
            .as_array()
            .unwrap()
            .iter()
            .map(|day| day["installs"].as_i64().unwrap())
            .sum::<i64>(),
        1
    );

    let response = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/agent-store/{listing_id}/favorite"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await["favorited"], false);

    let response = app
        .clone()
        .oneshot(request(
            "PUT",
            &format!("/agents/{agent_id}/store"),
            Some(TOKEN),
            Some(json!({"category": "invalid"})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("invalid_agent_store_category")
    );

    let response = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/agents/{agent_id}/store"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await["published"], false);

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/agent-store/{listing_id}/public"),
            None,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    let response = app
        .oneshot(request("GET", "/agent-store", Some(TOKEN), None))
        .await
        .unwrap();
    assert!(body_json(response).await.as_array().unwrap().is_empty());
}

#[tokio::test]
async fn agent_store_policy_controls_browsing_and_publishing() {
    let app = router(Role::Owner, MockBackend::default());
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/agents",
            Some(TOKEN),
            Some(json!({
                "name": "researcher",
                "description": "Finds papers",
                "model": "mock-model"
            })),
        ))
        .await
        .unwrap();
    let agent_id = body_json(response).await["id"].as_str().unwrap().to_owned();

    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            "/space/settings",
            Some(TOKEN),
            Some(json!({
                "agent_store_browsing_enabled": false,
                "agent_store_publishing_enabled": false
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let settings = body_json(response).await;
    assert_eq!(settings["agent_store_browsing_enabled"], json!(false));
    assert_eq!(settings["agent_store_publishing_enabled"], json!(false));

    let response = app
        .clone()
        .oneshot(request("GET", "/agent-store/policy", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(
        body_json(response).await,
        json!({"browsing_enabled": false, "publishing_enabled": false})
    );

    let response = app
        .clone()
        .oneshot(request("GET", "/agent-store", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        body_json(response).await["code"],
        json!("agent_store_disabled")
    );

    let response = app
        .clone()
        .oneshot(request(
            "PUT",
            &format!("/agents/{agent_id}/store"),
            Some(TOKEN),
            Some(json!({"category": "research", "tags": []})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        body_json(response).await["code"],
        json!("agent_store_publishing_disabled")
    );

    let response = app
        .oneshot(request(
            "PATCH",
            "/space/settings",
            Some(TOKEN),
            Some(json!({
                "agent_store_browsing_enabled": true,
                "agent_store_publishing_enabled": true
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn openapi_import_builds_agent_actions_without_exposing_secrets() {
    let app = router(Role::Owner, MockBackend::default());
    let response = app
        .oneshot(request(
            "POST",
            "/agent-actions/openapi",
            Some(TOKEN),
            Some(json!({
                "openapi": {
                    "openapi": "3.0.3",
                    "servers": [{"url": "https://api.example.invalid/v1"}],
                    "paths": {
                        "/users/{id}": {
                            "get": {
                                "operationId": "lookupUser",
                                "summary": "Look up a user",
                                "parameters": [{
                                    "name": "id",
                                    "in": "path",
                                    "required": true,
                                    "schema": {"type": "string"}
                                }, {
                                    "name": "verbose",
                                    "in": "query",
                                    "schema": {"type": "boolean"}
                                }]
                            }
                        }
                    }
                }
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let actions = body_json(response).await;
    assert_eq!(actions[0]["name"], json!("lookupUser"));
    assert_eq!(actions[0]["method"], json!("GET"));
    assert_eq!(
        actions[0]["url"],
        json!("https://api.example.invalid/v1/users/{id}")
    );
    assert_eq!(actions[0]["parameters"][0]["location"], json!("path"));
    assert_eq!(actions[0]["auth_type"], json!("none"));
    assert!(actions[0].get("auth_secret").is_none());
}

#[tokio::test]
async fn openapi_yaml_import_resolves_local_parameters_request_bodies_and_schemas() {
    let app = router(Role::Owner, MockBackend::default());
    let response = app
        .oneshot(request(
            "POST",
            "/agent-actions/openapi",
            Some(TOKEN),
            Some(json!({
                "openapi": r#"
openapi: 3.0.3
servers:
  - url: https://api.example.invalid/v1
paths:
  /users/{id}:
    parameters:
      - $ref: '#/components/parameters/UserId'
    get:
      operationId: lookupUser
      summary: Look up a user
      parameters:
        - $ref: '#/components/parameters/Verbose'
      responses:
        '200':
          description: ok
    post:
      operationId: updateUser
      summary: Update a user
      requestBody:
        $ref: '#/components/requestBodies/UserPatch'
      responses:
        '200':
          description: ok
components:
  parameters:
    UserId:
      name: id
      in: path
      required: true
      schema:
        $ref: '#/components/schemas/UserId'
    Verbose:
      name: verbose
      in: query
      schema:
        type: boolean
  requestBodies:
    UserPatch:
      required: true
      content:
        application/json:
          schema:
            $ref: '#/components/schemas/UserPatch'
  schemas:
    UserId:
      type: string
      minLength: 1
    UserPatch:
      type: object
      properties:
        profile:
          $ref: '#/components/schemas/Profile'
        parent:
          $ref: '#/components/schemas/UserPatch'
    Profile:
      type: object
      properties:
        name:
          type: string
"#
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let actions = body_json(response).await;
    let actions = actions.as_array().unwrap();
    assert_eq!(actions.len(), 2);
    assert_eq!(actions[0]["name"], json!("lookupUser"));
    assert_eq!(
        actions[0]["parameters"][0]["schema"]["type"],
        json!("string")
    );
    assert_eq!(actions[0]["parameters"][0]["schema"]["minLength"], json!(1));
    assert_eq!(
        actions[0]["parameters"][1]["schema"]["type"],
        json!("boolean")
    );
    assert_eq!(actions[1]["name"], json!("updateUser"));
    assert_eq!(actions[1]["request_body_required"], json!(true));
    assert_eq!(
        actions[1]["request_body"]["properties"]["profile"]["properties"]["name"]["type"],
        json!("string")
    );
    assert_eq!(
        actions[1]["request_body"]["properties"]["parent"],
        json!({})
    );
    assert!(
        !serde_json::Value::Array(actions.to_vec())
            .to_string()
            .contains("\"$ref\"")
    );
}

#[tokio::test]
async fn openapi_import_rejects_external_refs() {
    let app = router(Role::Owner, MockBackend::default());
    let response = app
        .oneshot(request(
            "POST",
            "/agent-actions/openapi",
            Some(TOKEN),
            Some(json!({
                "openapi": {
                    "openapi": "3.1.0",
                    "servers": [{"url": "https://api.example.invalid"}],
                    "paths": {
                        "/users": {
                            "get": {
                                "operationId": "listUsers",
                                "parameters": [{
                                    "$ref": "./common.yaml#/components/parameters/Limit"
                                }]
                            }
                        }
                    }
                }
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("external_openapi_ref_unsupported")
    );
}

#[tokio::test]
async fn agent_action_oauth_start_callback_and_disconnect_work() {
    let (state, _) = state(Role::Owner, MockBackend::default());
    let app = build_router(state.clone());
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/agents",
            Some(TOKEN),
            Some(json!({
                "name": "oauth-agent",
                "model": "mock-model",
                "actions": [{
                    "name": "lookup",
                    "method": "GET",
                    "url": "https://api.example.invalid/users",
                    "auth_type": "oauth",
                    "oauth_authorization_url": "https://auth.example.invalid/authorize",
                    "oauth_token_url": "https://auth.example.invalid/token",
                    "oauth_client_id": "client-123",
                    "oauth_client_secret": "client-secret",
                    "oauth_scopes": ["read", "write"],
                    "oauth_token_exchange_method": "default"
                }]
            })),
        ))
        .await
        .unwrap();
    let status = response.status();
    let text = body_text(response).await;
    assert_eq!(status, StatusCode::CREATED, "{text}");
    let agent: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(agent["actions"][0]["auth_type"], json!("oauth"));
    assert_eq!(agent["actions"][0]["has_oauth_client_secret"], true);
    assert_eq!(agent["actions"][0]["oauth_connected"], false);
    assert!(agent["actions"][0].get("oauth_client_secret").is_none());
    let id = agent["id"].as_str().unwrap();

    let start = Request::builder()
        .method("POST")
        .uri(format!("/agents/{id}/actions/lookup/oauth/start"))
        .header("authorization", format!("Bearer {TOKEN}"))
        .header("host", "api.lanting.example")
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(start).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert!(
        body["authorization_url"]
            .as_str()
            .unwrap()
            .contains("state=test-agent-state")
    );

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            "/agent-actions/oauth/callback?code=test-code&state=test-agent-state",
            None,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(body_text(response).await.contains("Action 授权成功"));

    let response = app
        .clone()
        .oneshot(request("GET", "/agents", Some(TOKEN), None))
        .await
        .unwrap();
    let listed = body_json(response).await;
    assert_eq!(listed[0]["actions"][0]["oauth_connected"], true);

    let other_user = UserId::new(Uuid::from_u128(0x0f0f));
    let other_agents = state
        .backend
        .list_agents(tenant_id(), space_id(), other_user)
        .await
        .unwrap();
    assert!(!other_agents[0].actions[0].oauth_connected);
    let agent_id: AgentId = id.parse().unwrap();
    let other_view = state
        .backend
        .disconnect_agent_action_oauth(tenant_id(), space_id(), other_user, agent_id, "lookup")
        .await
        .unwrap();
    assert!(!other_view.actions[0].oauth_connected);
    let owner_agents = state
        .backend
        .list_agents(tenant_id(), space_id(), UserId::new(Uuid::from_u128(0x0e)))
        .await
        .unwrap();
    assert!(owner_agents[0].actions[0].oauth_connected);

    let response = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/agents/{id}/actions/lookup/oauth"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        body_json(response).await["actions"][0]["oauth_connected"],
        false
    );

    let response = app
        .oneshot(request(
            "GET",
            "/agent-actions/oauth/callback?code=test-code&state=wrong-state",
            None,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn shared_agents_expose_safe_profiles_and_install_as_copies() {
    let app = router(Role::Owner, MockBackend::default());
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/agents",
            Some(TOKEN),
            Some(json!({
                "name": "researcher",
                "description": "Research helper",
                "system_prompt": "private instructions",
                "model": "mock-model",
                "tools": ["search_knowledge"],
                "conversation_starters": ["Summarize this"],
                "knowledge_collection_ids": [
                    "00000000-0000-0000-0000-0000000001c1"
                ]
            })),
        ))
        .await
        .unwrap();
    let agent = body_json(response).await;
    let agent_id = agent["id"].as_str().unwrap().to_owned();

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/agents/{agent_id}/shares"),
            Some(TOKEN),
            Some(json!({})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let created = body_json(response).await;
    let token = created["token"].as_str().unwrap().to_owned();
    let share_id = created["share"]["id"].as_str().unwrap().to_owned();
    assert_eq!(created["path"], format!("/agent-shares/{token}"));

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/agent-shares/{token}"),
            None,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let html = String::from_utf8(body.to_vec()).unwrap();
    assert!(html.contains("researcher"));
    assert!(html.contains("Research helper"));
    assert!(html.contains(&token));
    assert!(!html.contains("private instructions"));

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/agent-shares/{token}/json"),
            None,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let profile = body_json(response).await;
    assert_eq!(profile["name"], "researcher");
    assert_eq!(profile["description"], "Research helper");
    assert_eq!(profile["conversation_starters"][0], "Summarize this");
    assert!(profile.get("system_prompt").is_none());
    assert!(profile.get("knowledge_collection_ids").is_none());

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/agent-shares/{token}/install"),
            Some(TOKEN),
            Some(json!({})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let installed = body_json(response).await;
    assert_eq!(installed["name"], "researcher (1)");
    assert_eq!(installed["system_prompt"], "private instructions");
    assert_eq!(installed["knowledge_collection_ids"], json!([]));
    assert_eq!(installed["version"], 1);

    let response = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/agent-shares/{share_id}"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(body_json(response).await["revoked_at"].is_string());

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/agent-shares/{token}"),
            None,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    let response = app
        .oneshot(request(
            "POST",
            &format!("/agent-shares/{token}/install"),
            Some(TOKEN),
            Some(json!({})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn builder_profile_verifies_domains_and_snapshots_store_metadata() {
    let app = router_with_builder_verifier(Role::Owner, MockBackend::default(), true);
    let response = app
        .clone()
        .oneshot(request("GET", "/me/builder-profile", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let profile = body_json(response).await;
    assert_eq!(profile["display_name"], json!("Member"));
    assert_eq!(profile["domain_verified"], json!(false));

    let response = app
        .clone()
        .oneshot(request(
            "PUT",
            "/me/builder-profile",
            Some(TOKEN),
            Some(json!({
                "display_name": "Ada Labs",
                "website_url": "HTTPS://Docs.Example.com/assistant"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let profile = body_json(response).await;
    assert_eq!(profile["display_name"], json!("Ada Labs"));
    assert_eq!(profile["domain"], json!("docs.example.com"));
    assert_eq!(profile["domain_verified"], json!(false));
    assert_eq!(
        profile["verification_record"],
        json!("_lanting.docs.example.com")
    );
    assert!(profile["verification_token"].as_str().is_some());

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/me/builder-profile/verify",
            Some(TOKEN),
            Some(json!({})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let verified = body_json(response).await;
    assert_eq!(verified["domain_verified"], json!(true));
    assert!(
        verified
            .get("verification_token")
            .is_some_and(Value::is_null)
    );

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/agents",
            Some(TOKEN),
            Some(json!({
                "name": "Paper Scout",
                "description": "Finds papers",
                "model": "mock-model"
            })),
        ))
        .await
        .unwrap();
    let agent = body_json(response).await;
    let agent_id = agent["id"].as_str().unwrap().to_owned();
    let response = app
        .clone()
        .oneshot(request(
            "PUT",
            &format!("/agents/{agent_id}/store"),
            Some(TOKEN),
            Some(json!({"category": "research", "tags": ["papers"]})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let listing = body_json(response).await;
    assert_eq!(listing["creator_name"], json!("Ada Labs"));
    assert_eq!(
        listing["creator_website"],
        json!("https://docs.example.com/assistant")
    );
    assert_eq!(listing["creator_domain"], json!("docs.example.com"));
    assert_eq!(listing["creator_domain_verified"], json!(true));

    let response = app
        .clone()
        .oneshot(request(
            "PUT",
            "/me/builder-profile",
            Some(TOKEN),
            Some(json!({
                "display_name": "Ada Labs",
                "website_url": "ftp://docs.example.com"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("invalid_builder_website")
    );

    let rejected = router_with_builder_verifier(Role::Owner, MockBackend::default(), false);
    rejected
        .clone()
        .oneshot(request(
            "PUT",
            "/me/builder-profile",
            Some(TOKEN),
            Some(json!({
                "display_name": "Ada Labs",
                "website_url": "https://docs.example.com"
            })),
        ))
        .await
        .unwrap();
    let response = rejected
        .oneshot(request(
            "POST",
            "/me/builder-profile/verify",
            Some(TOKEN),
            Some(json!({})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("builder_domain_not_verified")
    );
}

#[tokio::test]
async fn workspace_domains_verify_and_auto_join_policy_lifecycle() {
    let app = router_with_builder_verifier(Role::Owner, MockBackend::default(), true);

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/space/domains",
            Some(TOKEN),
            Some(json!({
                "domain": "Docs.Example.COM.",
                "auto_join_role": "admin"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("invalid_auto_join_role")
    );

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/space/domains",
            Some(TOKEN),
            Some(json!({
                "domain": "localhost",
                "auto_join_role": "member"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("invalid_workspace_domain")
    );

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/space/domains",
            Some(TOKEN),
            Some(json!({
                "domain": "Docs.Example.COM.",
                "auto_join_role": "member"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let created = body_json(response).await;
    let id = created["id"].as_str().unwrap().to_owned();
    assert_eq!(created["domain"], json!("docs.example.com"));
    assert_eq!(created["auto_join_role"], json!("member"));
    assert_eq!(created["verified"], json!(false));
    assert_eq!(
        created["verification_record"],
        json!("_lanting.docs.example.com")
    );
    assert!(
        created["verification_value"]
            .as_str()
            .is_some_and(|value| value.starts_with("lanting-verification="))
    );

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/space/domains",
            Some(TOKEN),
            Some(json!({
                "domain": "docs.example.com",
                "auto_join_role": "viewer"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);

    let response = app
        .clone()
        .oneshot(request("GET", "/space/domains", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await.as_array().unwrap().len(), 1);

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/space/domains/{id}/verify"),
            Some(TOKEN),
            Some(json!({})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let verified = body_json(response).await;
    assert_eq!(verified["verified"], json!(true));
    assert!(verified["verification_token"].is_null());
    assert!(verified["verification_record"].is_null());
    assert!(verified["verified_at"].is_string());

    let response = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/space/domains/{id}"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);

    let response = app
        .clone()
        .oneshot(request("GET", "/space/domains", Some(TOKEN), None))
        .await
        .unwrap();
    assert!(body_json(response).await.as_array().unwrap().is_empty());
}

#[tokio::test]
async fn workspace_domain_management_requires_verified_dns_and_admin_role() {
    let rejected = router_with_builder_verifier(Role::Owner, MockBackend::default(), false);
    let response = rejected
        .clone()
        .oneshot(request(
            "POST",
            "/space/domains",
            Some(TOKEN),
            Some(json!({
                "domain": "example.com",
                "auto_join_role": "viewer"
            })),
        ))
        .await
        .unwrap();
    let created = body_json(response).await;
    let id = created["id"].as_str().unwrap().to_owned();
    let response = rejected
        .clone()
        .oneshot(request(
            "POST",
            &format!("/space/domains/{id}/verify"),
            Some(TOKEN),
            Some(json!({})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("workspace_domain_not_verified")
    );

    let member = router(Role::Member, MockBackend::default());
    let response = member
        .clone()
        .oneshot(request(
            "POST",
            "/space/domains",
            Some(TOKEN),
            Some(json!({
                "domain": "example.com",
                "auto_join_role": "member"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let response = member
        .oneshot(request("GET", "/space/domains", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn profile_display_name_and_preferences_can_be_updated() {
    let app = router(Role::Owner, MockBackend::default());
    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            "/me",
            Some(TOKEN),
            Some(json!({
                "display_name": "  Ada  ",
                "preferences": {
                    "default_model": "openai:gpt-4o",
                    "show_archived": true,
                    "nickname": "Ada",
                    "occupation": "Researcher",
                    "about_user": "Builds developer tools",
                    "custom_instructions": "Prefer concrete examples",
                    "speech_language": "en-US"
                }
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let updated = body_json(response).await;
    assert_eq!(updated["display_name"], json!("Ada"));
    assert_eq!(updated["preferences"]["show_archived"], json!(true));
    assert_eq!(updated["preferences"]["nickname"], json!("Ada"));
    assert_eq!(updated["preferences"]["occupation"], json!("Researcher"));
    assert_eq!(
        updated["preferences"]["about_user"],
        json!("Builds developer tools")
    );
    assert_eq!(
        updated["preferences"]["custom_instructions"],
        json!("Prefer concrete examples")
    );
    assert_eq!(updated["preferences"]["speech_language"], json!("en-US"));

    let response = app
        .clone()
        .oneshot(request("GET", "/me", Some(TOKEN), None))
        .await
        .unwrap();
    let current = body_json(response).await;
    assert_eq!(current["display_name"], json!("Ada"));
    assert_eq!(
        current["preferences"]["default_model"],
        json!("openai:gpt-4o")
    );

    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            "/me",
            Some(TOKEN),
            Some(json!({"preferences": ["not", "an", "object"]})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("invalid_preferences")
    );

    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            "/me",
            Some(TOKEN),
            Some(json!({"preferences": {"nickname": 42}})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("invalid_preferences")
    );

    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            "/me",
            Some(TOKEN),
            Some(json!({"preferences": {"speech_language": "xx-XX"}})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("invalid_preferences")
    );

    let response = app
        .oneshot(request(
            "PATCH",
            "/me",
            Some(TOKEN),
            Some(json!({"display_name": "   "})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("invalid_display_name")
    );
}

#[tokio::test]
async fn account_data_can_be_exported_and_account_deleted() {
    let app = router(
        Role::Owner,
        MockBackend::default().with_session(session_id()),
    );
    let response = app
        .clone()
        .oneshot(request("GET", "/me/export", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let exported = body_json(response).await;
    assert!(exported["user"]["email"].is_string());
    assert!(exported["sessions"].is_array());
    assert!(exported["memories"].is_array());
    assert!(exported.get("credentials").is_none());
    assert!(exported.get("pat_tokens").is_none());
    assert_eq!(exported["github_connection"]["connected"], json!(false));

    let response = app
        .oneshot(request("DELETE", "/me", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn a_viewer_may_read_collections_but_not_write_them() {
    let app = router(
        Role::Viewer,
        MockBackend::default().with_collection(collection_id(), "Handbook"),
    );

    let response = app
        .clone()
        .oneshot(request("GET", "/collections", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await.as_array().unwrap().len(), 1);

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/collections",
            Some(TOKEN),
            Some(json!({ "name": "Handbook" })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let error = body_json(response).await;
    assert_eq!(error["code"], json!("forbidden"));
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains("write_knowledge")
    );

    let response = app
        .oneshot(request(
            "DELETE",
            &format!("/collections/{}", collection_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn an_empty_collection_name_is_rejected() {
    let app = router(Role::Owner, MockBackend::default());

    let response = app
        .oneshot(request(
            "POST",
            "/collections",
            Some(TOKEN),
            Some(json!({ "name": "   " })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(response).await["code"], json!("empty_name"));
}

#[tokio::test]
async fn documents_are_created_pending_and_listed() {
    let app = router(Role::Member, MockBackend::default());
    let content = "hello knowledge";

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/documents",
            Some(TOKEN),
            Some(json!({
                "collection_id": collection_id().to_string(),
                "name": "handbook.md",
                "mime": "text/markdown; charset=utf-8",
                "content": content,
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let created = body_json(response).await;
    assert_eq!(created["id"], json!(document_id().to_string()));
    assert_eq!(created["collection_id"], json!(collection_id().to_string()));
    assert_eq!(created["name"], json!("handbook.md"));
    // The MIME parameters are stripped and the type is lowercased.
    assert_eq!(created["mime"], json!("text/markdown"));
    assert_eq!(created["byte_size"], json!(content.len() as i64));
    assert_eq!(created["status"], json!("pending"));
    assert_eq!(created["error"], Value::Null);
    // The extracted text never travels back to the client.
    assert!(!created.as_object().unwrap().contains_key("content"));

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/documents?collection_id={}", collection_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let documents = body_json(response).await;
    assert_eq!(documents.as_array().unwrap().len(), 1);
    assert_eq!(documents[0]["status"], json!("pending"));

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/documents?collection_id={}", Uuid::from_u128(0xdead)),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(body_json(response).await.as_array().unwrap().is_empty());

    let response = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/documents/{}", document_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);

    let response = app
        .oneshot(request("GET", "/documents", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(body_json(response).await.as_array().unwrap().is_empty());
}

#[tokio::test]
async fn direct_document_uploads_return_a_presigned_url_and_register_the_object() {
    let state = state(Role::Owner, MockBackend::default())
        .0
        .with_object_store(Some(lanting_knowledge::S3Store::new(
            "http://localhost:9000",
            "lanting",
            "us-east-1",
            "lanting",
            "lanting_dev_changeme",
        )));
    let app = build_router(state);

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/documents/uploads",
            Some(TOKEN),
            Some(json!({
                "name": "report.pdf",
                "mime": "application/pdf",
                "byte_size": 1234
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let upload = body_json(response).await;
    let object_key = upload["object_key"].as_str().unwrap().to_owned();
    assert!(object_key.starts_with(&format!("{}/{}/", tenant_id(), space_id())));
    assert!(
        upload["upload_url"]
            .as_str()
            .unwrap()
            .contains("X-Amz-Signature=")
    );

    let response = app
        .oneshot(request(
            "POST",
            "/documents",
            Some(TOKEN),
            Some(json!({
                "name": "report.pdf",
                "mime": "application/pdf",
                "object_key": object_key.clone(),
                "byte_size": 1234
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let document = body_json(response).await;
    assert_eq!(document["object_key"], json!(object_key));
    assert_eq!(document["status"], json!("pending"));
}

#[tokio::test]
async fn personal_file_library_uploads_lists_attaches_and_deletes_files() {
    let (store, objects) = start_fake_s3().await;
    let state = state(Role::Owner, MockBackend::default())
        .0
        .with_object_store(Some(store));
    let app = build_router(state);

    let response = app
        .clone()
        .oneshot(raw_request(
            "POST",
            "/files?name=notes.txt&mime=text%2Fplain",
            Some(TOKEN),
            "text/plain",
            "library marker",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let file = body_json(response).await;
    assert_eq!(file["name"], json!("notes.txt"));
    assert_eq!(file["kind"], json!("text"));
    assert!(file.get("object_key").is_none());
    let file_id = file["id"].as_str().unwrap().to_owned();
    assert_eq!(objects.lock().unwrap().len(), 1);

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            "/files?kind=text&limit=20",
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let listed = body_json(response).await;
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["id"], json!(file_id));

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/files/{file_id}/content"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_text(response).await, "library marker");

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/files/{file_id}/exports"),
            Some(TOKEN),
            Some(json!({"expires_in_seconds": 60})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let ticket = body_json(response).await;
    assert_eq!(ticket["file_id"], json!(file_id));
    assert_eq!(ticket["filename"], json!("notes.txt"));
    assert_eq!(ticket["mime"], json!("text/plain"));
    let export_path = ticket["path"].as_str().unwrap().to_owned();
    assert!(export_path.starts_with("/file-exports/"));

    let response = app
        .clone()
        .oneshot(request("GET", &export_path, None, None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "private, no-store");
    assert!(
        response.headers()["content-disposition"]
            .to_str()
            .unwrap()
            .contains("notes.txt")
    );
    assert_eq!(body_text(response).await, "library marker");

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/sessions",
            Some(TOKEN),
            Some(json!({"title": "library run"})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/runs", session_id()),
            Some(TOKEN),
            Some(json!({
                "input": {"type": "text", "text": "summarize"},
                "attachments": [{"type": "file", "file_id": file_id}]
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/files?name=payload.exe&mime=application%2Fx-msdownload",
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("unsupported_file_type")
    );

    let response = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/files/{file_id}"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert!(objects.lock().unwrap().is_empty());
    let response = app
        .clone()
        .oneshot(request("GET", &export_path, None, None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    let response = app
        .oneshot(request("GET", "/files", Some(TOKEN), None))
        .await
        .unwrap();
    assert!(body_json(response).await.as_array().unwrap().is_empty());
}

#[tokio::test]
async fn only_plain_text_documents_are_accepted() {
    let app = router(Role::Member, MockBackend::default());

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/documents",
            Some(TOKEN),
            Some(json!({
                "name": "report.pdf",
                "mime": "application/pdf",
                "content": "%PDF-1.7 placeholder",
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let error = body_json(response).await;
    assert_eq!(error["code"], json!("unsupported_mime"));
    assert!(error["message"].as_str().unwrap().contains("text/plain"));

    for mime in ["text/plain", "text/markdown", "text/html"] {
        let response = app
            .clone()
            .oneshot(request(
                "POST",
                "/documents",
                Some(TOKEN),
                Some(json!({ "name": "doc", "mime": mime, "content": "body" })),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED, "mime {mime}");
    }
}

#[tokio::test]
async fn an_empty_document_is_rejected() {
    let app = router(Role::Member, MockBackend::default());

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/documents",
            Some(TOKEN),
            Some(json!({ "name": "  ", "mime": "text/plain", "content": "body" })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(response).await["code"], json!("empty_name"));

    let response = app
        .oneshot(request(
            "POST",
            "/documents",
            Some(TOKEN),
            Some(json!({ "name": "doc", "mime": "text/plain", "content": "  \n " })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(response).await["code"], json!("empty_content"));
}

#[tokio::test]
async fn an_oversized_document_is_rejected() {
    let app = router(Role::Member, MockBackend::default());

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/documents",
            Some(TOKEN),
            Some(json!({
                "name": "huge.md",
                "mime": "text/markdown",
                "content": "a".repeat(MAX_CONTENT_BYTES + 1),
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let error = body_json(response).await;
    assert_eq!(error["code"], json!("content_too_large"));
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains(&MAX_CONTENT_BYTES.to_string())
    );

    // Exactly at the cap is still accepted: the limit is inclusive.
    let response = app
        .oneshot(request(
            "POST",
            "/documents",
            Some(TOKEN),
            Some(json!({
                "name": "big.md",
                "mime": "text/markdown",
                "content": "a".repeat(MAX_CONTENT_BYTES),
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(
        body_json(response).await["byte_size"],
        json!(MAX_CONTENT_BYTES)
    );
}

#[tokio::test]
async fn a_viewer_may_read_documents_but_not_upload_them() {
    let app = router(
        Role::Viewer,
        MockBackend::default().with_document(document_id(), "handbook.md"),
    );

    let response = app
        .clone()
        .oneshot(request("GET", "/documents", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await.as_array().unwrap().len(), 1);

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/documents",
            Some(TOKEN),
            Some(json!({ "name": "doc", "mime": "text/plain", "content": "body" })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let response = app
        .oneshot(request(
            "DELETE",
            &format!("/documents/{}", document_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn knowledge_search_returns_fused_hits() {
    let app = router(Role::Viewer, MockBackend::default().with_hit(hit()));

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!(
                "/knowledge/search?q=postgres&collection_id={}&top_k=5",
                collection_id()
            ),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let hits = body_json(response).await;
    assert_eq!(hits.as_array().unwrap().len(), 1);
    assert_eq!(hits[0]["chunk_id"], json!(chunk_id().to_string()));
    assert_eq!(hits[0]["document_id"], json!(document_id().to_string()));
    assert_eq!(hits[0]["document_name"], json!("handbook.md"));
    assert_eq!(
        hits[0]["content"],
        json!("lanting keeps run events in postgres")
    );
    assert_eq!(hits[0]["page"], json!(2));
    assert_eq!(hits[0]["char_offset"], json!(128));
    assert_eq!(hits[0]["score"], json!(0.5));

    // A query that matches nothing is an empty list, not an error.
    let response = app
        .oneshot(request(
            "GET",
            "/knowledge/search?q=tantivy",
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(body_json(response).await.as_array().unwrap().is_empty());
}

#[tokio::test]
async fn a_knowledge_hit_opens_its_source_citation() {
    let app = router(
        Role::Owner,
        MockBackend::default().with_hit(SearchHitView {
            chunk_id: chunk_id(),
            document_id: document_id(),
            document_name: "handbook.md".to_owned(),
            content: "lanting keeps run events in postgres".to_owned(),
            page: Some(3),
            char_offset: 42,
            score: 0.5,
        }),
    );
    let response = app
        .oneshot(request(
            "GET",
            &format!("/chunks/{}", chunk_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let citation = body_json(response).await;
    assert_eq!(citation["document_name"], json!("handbook.md"));
    assert_eq!(citation["page"], json!(3));
    assert_eq!(citation["char_offset"], json!(42));
}

#[tokio::test]
async fn knowledge_search_needs_a_query() {
    let app = router(Role::Viewer, MockBackend::default().with_hit(hit()));

    let response = app
        .clone()
        .oneshot(request("GET", "/knowledge/search?q=", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(response).await["code"], json!("empty_query"));

    // `top_k` is optional; the handler fills in the default.
    let response = app
        .oneshot(request(
            "GET",
            "/knowledge/search?q=postgres",
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn an_oversized_query_is_rejected() {
    let app = router(Role::Viewer, MockBackend::default().with_hit(hit()));

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/knowledge/search?q={}", "q".repeat(MAX_QUERY_CHARS + 1)),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let error = body_json(response).await;
    assert_eq!(error["code"], json!("query_too_long"));
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains(&MAX_QUERY_CHARS.to_string())
    );

    // A query of exactly the cap is still searched: the limit is inclusive.
    // (The mock backend matches by substring, so this query simply hits
    // nothing — what matters is that it is not refused.)
    let response = app
        .oneshot(request(
            "GET",
            &format!("/knowledge/search?q={}", "q".repeat(MAX_QUERY_CHARS)),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn knowledge_routes_require_a_token() {
    let app = router(Role::Owner, MockBackend::default());

    for uri in ["/collections", "/documents", "/knowledge/search?q=postgres"] {
        let response = app
            .clone()
            .oneshot(request("GET", uri, None, None))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{uri}");
    }
}

#[tokio::test]
async fn run_approvals_can_be_listed_and_decided() {
    let app = router(
        Role::Owner,
        MockBackend::default()
            .with_run(run_id(), session_id())
            .with_approval(run_id()),
    );

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/runs/{}/approvals", run_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let listed = body_json(response).await;
    assert_eq!(listed[0]["status"], json!("pending"));
    assert_eq!(listed[0]["tool_name"], json!("computer_exec"));

    let response = app
        .oneshot(request(
            "POST",
            &format!("/approvals/{}", approval_id()),
            Some(TOKEN),
            Some(json!({"decision": "approved"})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await["status"], json!("approved"));
}

#[tokio::test]
async fn computers_list_create_get_delete_roundtrip() {
    let app = router(
        Role::Owner,
        MockBackend::default().with_computer(computer_id(), "seeded", ComputerState::Ready),
    );

    let response = app
        .clone()
        .oneshot(request("GET", "/computers", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let listed = body_json(response).await;
    assert_eq!(listed.as_array().unwrap().len(), 1);
    for field in [
        "id",
        "name",
        "state",
        "image",
        "cpu_limit",
        "memory_mb",
        "expires_at",
        "created_at",
    ] {
        assert!(
            listed[0].as_object().unwrap().contains_key(field),
            "Computer must carry `{field}`"
        );
    }
    assert_eq!(listed[0]["state"], json!("ready"));

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/computers",
            Some(TOKEN),
            Some(json!({ "name": "demo", "cpu_limit": 1, "memory_mb": 512 })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let created = body_json(response).await;
    assert_eq!(created["name"], json!("demo"));
    assert_eq!(created["image"], json!(lanting_computer::DEFAULT_IMAGE));
    assert_eq!(created["cpu_limit"], json!(1));
    assert_eq!(created["memory_mb"], json!(512));
    assert_eq!(created["state"], json!("ready"));
    let created_id = created["id"].as_str().unwrap().to_owned();

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/computers/{created_id}"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await["id"], json!(created_id));

    for _ in 0..2 {
        let response = app
            .clone()
            .oneshot(request(
                "DELETE",
                &format!("/computers/{created_id}"),
                Some(TOKEN),
                None,
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
    }

    let response = app
        .clone()
        .oneshot(request("GET", "/computers", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(body_json(response).await.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn computer_browser_route_controls_the_daemon_and_requires_write_access() {
    let ops = Arc::new(RecordingComputerOps::default());
    let app = build_router(
        state(
            Role::Owner,
            MockBackend::default().with_computer(computer_id(), "seeded", ComputerState::Ready),
        )
        .0
        .with_computer_ops(ops.clone()),
    );
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/computers/{}/browser", computer_id()),
            Some(TOKEN),
            Some(json!({"action": "open", "url": "https://example.com"})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["action"], json!("open"));
    assert_eq!(body["url"], json!("https://example.com"));
    assert_eq!(body["title"], json!("Example Domain"));
    assert_eq!(body["elements"][0]["ref"], json!("1"));
    let recorded = ops.browser_requests.lock().unwrap().clone();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].action, "open");
    assert_eq!(recorded[0].url.as_deref(), Some("https://example.com"));

    let viewer = build_router(
        state(
            Role::Viewer,
            MockBackend::default().with_computer(computer_id(), "seeded", ComputerState::Ready),
        )
        .0
        .with_computer_ops(ops),
    );
    let denied = viewer
        .oneshot(request(
            "POST",
            &format!("/computers/{}/browser", computer_id()),
            Some(TOKEN),
            Some(json!({"action": "snapshot"})),
        ))
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn environment_profiles_prepare_computers_and_run_setup_scripts() {
    let ops = Arc::new(RecordingComputerOps::default());
    let app = build_router(
        state(Role::Owner, MockBackend::default())
            .0
            .with_computer_ops(ops.clone()),
    );
    let created = app
        .clone()
        .oneshot(request(
            "POST",
            "/environments",
            Some(TOKEN),
            Some(json!({
                "name": "rust-dev",
                "description": "Rust development",
                "image": "ubuntu-24.04",
                "cpu_limit": 4,
                "memory_mb": 8192,
                "install_script": "echo install",
                "start_script": "echo start",
                "env_vars": {"RUST_LOG": "debug", "CARGO_TERM_COLOR": "always"},
                "required_secrets": ["api_key", "wireguard_config"],
                "network_secrets": ["api_key"],
                "vpn_secret": "wireguard_config",
                "allowed_hosts": [".github.com", "API.OPENAI.COM"],
                "published": true,
                "visibility": "space"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let created = body_json(created).await;
    let environment_id = created["id"].as_str().unwrap().to_owned();
    assert_eq!(created["published"], json!(true));
    assert_eq!(created["visibility"], json!("space"));
    assert_eq!(created["env_vars"]["RUST_LOG"], json!("debug"));
    assert_eq!(
        created["required_secrets"],
        json!(["API_KEY", "WIREGUARD_CONFIG"])
    );
    assert_eq!(created["network_secrets"], json!(["API_KEY"]));
    assert_eq!(created["vpn_secret"], json!("WIREGUARD_CONFIG"));
    assert_eq!(
        created["allowed_hosts"],
        json!([".github.com", "api.openai.com"])
    );
    assert_eq!(created["can_edit"], json!(true));

    let missing_secret = app
        .clone()
        .oneshot(request(
            "POST",
            "/computers",
            Some(TOKEN),
            Some(json!({"environment_id": environment_id})),
        ))
        .await
        .unwrap();
    assert_eq!(missing_secret.status(), StatusCode::CONFLICT);
    assert_eq!(
        body_json(missing_secret).await["code"],
        json!("missing_environment_secrets")
    );
    let stored_secret = app
        .clone()
        .oneshot(request(
            "PUT",
            "/me/environment-secrets/api_key",
            Some(TOKEN),
            Some(json!({"value": "placeholder-secret"})),
        ))
        .await
        .unwrap();
    assert_eq!(stored_secret.status(), StatusCode::OK);
    assert_eq!(body_json(stored_secret).await["name"], json!("API_KEY"));
    let listed_secrets = app
        .clone()
        .oneshot(request("GET", "/me/environment-secrets", Some(TOKEN), None))
        .await
        .unwrap();
    let listed_secrets = body_json(listed_secrets).await;
    assert_eq!(listed_secrets.as_array().unwrap().len(), 1);
    assert_eq!(listed_secrets[0]["name"], json!("API_KEY"));
    assert!(listed_secrets[0].get("value").is_none());
    let still_missing_vpn = app
        .clone()
        .oneshot(request(
            "POST",
            "/computers",
            Some(TOKEN),
            Some(json!({"environment_id": environment_id})),
        ))
        .await
        .unwrap();
    assert_eq!(still_missing_vpn.status(), StatusCode::CONFLICT);
    let vpn_secret = app
        .clone()
        .oneshot(request(
            "PUT",
            "/me/environment-secrets/WIREGUARD_CONFIG",
            Some(TOKEN),
            Some(json!({"value": "[Interface]\nPrivateKey = test-only\n"})),
        ))
        .await
        .unwrap();
    assert_eq!(vpn_secret.status(), StatusCode::OK);

    let computer = app
        .clone()
        .oneshot(request(
            "POST",
            "/computers",
            Some(TOKEN),
            Some(json!({"environment_id": environment_id})),
        ))
        .await
        .unwrap();
    assert_eq!(computer.status(), StatusCode::CREATED);
    let computer = body_json(computer).await;
    assert_eq!(computer["name"], json!("rust-dev"));
    assert_eq!(computer["image"], json!("ubuntu-24.04"));
    assert_eq!(computer["cpu_limit"], json!(4));
    assert_eq!(computer["memory_mb"], json!(8192));
    assert_eq!(
        ops.commands.lock().unwrap().as_slice(),
        ["echo install", "echo start"]
    );

    let published = app
        .clone()
        .oneshot(request(
            "PATCH",
            &format!("/environments/{environment_id}"),
            Some(TOKEN),
            Some(json!({"published": false})),
        ))
        .await
        .unwrap();
    assert_eq!(published.status(), StatusCode::OK);
    assert_eq!(body_json(published).await["published"], json!(false));

    let listed = app
        .clone()
        .oneshot(request("GET", "/environments", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(body_json(listed).await.as_array().unwrap().len(), 1);

    let deleted = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/environments/{environment_id}"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(deleted.status(), StatusCode::NO_CONTENT);

    let failing = app
        .clone()
        .oneshot(request(
            "POST",
            "/environments",
            Some(TOKEN),
            Some(json!({
                "name": "broken",
                "install_script": "fail setup"
            })),
        ))
        .await
        .unwrap();
    let failing_id = body_json(failing).await["id"].as_str().unwrap().to_owned();
    let secret = app
        .clone()
        .oneshot(request(
            "POST",
            "/environments",
            Some(TOKEN),
            Some(json!({
                "name": "secret-env",
                "env_vars": {"API_TOKEN": "must-not-be-stored"}
            })),
        ))
        .await
        .unwrap();
    assert_eq!(secret.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(secret).await["code"],
        json!("invalid_environment_variables")
    );
    let contradictory = app
        .clone()
        .oneshot(request(
            "POST",
            "/environments",
            Some(TOKEN),
            Some(json!({
                "name": "private-published",
                "published": true,
                "visibility": "private"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(contradictory.status(), StatusCode::BAD_REQUEST);
    let invalid_host = app
        .clone()
        .oneshot(request(
            "POST",
            "/environments",
            Some(TOKEN),
            Some(json!({
                "name": "bad-egress",
                "allowed_hosts": ["http://example.com/path"]
            })),
        ))
        .await
        .unwrap();
    assert_eq!(invalid_host.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(invalid_host).await["code"],
        json!("invalid_environment_hosts")
    );
    let invalid_network_secret = app
        .clone()
        .oneshot(request(
            "POST",
            "/environments",
            Some(TOKEN),
            Some(json!({
                "name": "bad-network-secret",
                "network_secrets": ["API_KEY"]
            })),
        ))
        .await
        .unwrap();
    assert_eq!(invalid_network_secret.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(invalid_network_secret).await["code"],
        json!("invalid_environment_secrets")
    );
    let invalid_vpn = app
        .clone()
        .oneshot(request(
            "POST",
            "/environments",
            Some(TOKEN),
            Some(json!({
                "name": "bad-vpn",
                "vpn_secret": "WIREGUARD_CONFIG",
                "allowed_hosts": ["api.openai.com"]
            })),
        ))
        .await
        .unwrap();
    assert_eq!(invalid_vpn.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(invalid_vpn).await["code"],
        json!("invalid_environment_vpn")
    );
    let failed_setup = app
        .clone()
        .oneshot(request(
            "POST",
            "/computers",
            Some(TOKEN),
            Some(json!({"environment_id": failing_id})),
        ))
        .await
        .unwrap();
    assert_eq!(failed_setup.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(
        body_json(failed_setup).await["code"],
        json!("environment_setup_failed")
    );
    let deleted_secret = app
        .clone()
        .oneshot(request(
            "DELETE",
            "/me/environment-secrets/API_KEY",
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(deleted_secret.status(), StatusCode::NO_CONTENT);
    let deleted_vpn = app
        .oneshot(request(
            "DELETE",
            "/me/environment-secrets/WIREGUARD_CONFIG",
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(deleted_vpn.status(), StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn egress_broker_resolves_network_secrets_from_a_signed_policy() {
    let secret = b"0123456789abcdef0123456789abcdef";
    let app = build_router(
        state(Role::Owner, MockBackend::default())
            .0
            .with_egress_policy_secret(secret.to_vec()),
    );
    let stored = app
        .clone()
        .oneshot(request(
            "PUT",
            "/me/environment-secrets/API_KEY",
            Some(TOKEN),
            Some(json!({"value": "placeholder-secret"})),
        ))
        .await
        .unwrap();
    assert_eq!(stored.status(), StatusCode::OK);

    let claims = json!({
        "v": 1,
        "tenant_id": tenant_id(),
        "computer_id": computer_id(),
        "allowed_hosts": [],
        "network_secrets": ["API_KEY"]
    });
    let payload = serde_json::to_vec(&claims).unwrap();
    let mut mac = Hmac::<Sha256>::new_from_slice(secret).unwrap();
    mac.update(&payload);
    let token = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(&payload),
        URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
    );
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/internal/egress/credentials",
            Some(std::str::from_utf8(secret).unwrap()),
            Some(json!({"token": token})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get("cache-control")
            .and_then(|value| value.to_str().ok()),
        Some("no-store")
    );
    assert_eq!(
        body_json(response).await["values"]["API_KEY"],
        json!("placeholder-secret")
    );

    let invalid = app
        .clone()
        .oneshot(request(
            "POST",
            "/internal/egress/credentials",
            Some(std::str::from_utf8(secret).unwrap()),
            Some(json!({"token": "invalid"})),
        ))
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        body_json(invalid).await["code"],
        json!("invalid_egress_policy")
    );
    let unauthorized = app
        .oneshot(request(
            "POST",
            "/internal/egress/credentials",
            None,
            Some(json!({"token": token})),
        ))
        .await
        .unwrap();
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        body_json(unauthorized).await["code"],
        json!("invalid_broker_credentials")
    );
}

#[tokio::test]
async fn creating_a_computer_over_quota_is_409() {
    let app = router(
        Role::Owner,
        MockBackend::default().with_computer_quota_reached(),
    );

    let response = app
        .oneshot(request("POST", "/computers", Some(TOKEN), Some(json!({}))))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(
        body_json(response).await["code"],
        json!("computer_quota_exceeded")
    );
}

#[tokio::test]
async fn a_viewer_may_read_computers_but_not_create_them() {
    let app = router(
        Role::Viewer,
        MockBackend::default().with_computer(computer_id(), "seeded", ComputerState::Ready),
    );

    let response = app
        .clone()
        .oneshot(request("GET", "/computers", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let response = app
        .clone()
        .oneshot(request("GET", "/computers", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let response = app
        .clone()
        .oneshot(request("POST", "/computers", Some(TOKEN), Some(json!({}))))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn computer_routes_require_a_token() {
    let app = router(
        Role::Owner,
        MockBackend::default().with_computer(computer_id(), "seeded", ComputerState::Ready),
    );

    for uri in ["/computers", &format!("/computers/{}", computer_id())] {
        let response = app
            .clone()
            .oneshot(request("GET", uri, None, None))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{uri}");
    }

    let response = app
        .clone()
        .oneshot(request("POST", "/computers", None, Some(json!({}))))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    let response = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/computers/{}", computer_id()),
            None,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_terminal_route_authenticates_and_checks_tenant_membership() {
    let app = router(
        Role::Owner,
        MockBackend::default().with_computer(computer_id(), "seeded", ComputerState::Ready),
    );

    // No token at all: 401 even with valid upgrade headers.
    let response = app
        .clone()
        .oneshot(ws_request(
            &format!("/computers/{}/terminal", computer_id()),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    // Unknown computer in this tenant: 404.
    let response = app
        .clone()
        .oneshot(ws_request(
            &format!("/computers/{}/terminal", Uuid::from_u128(0xdead)),
            Some(TOKEN),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    // A known computer of the tenant passes auth and the tenant check; the
    // router-level test has no hyper upgrade state, so the upgrade itself is
    // rejected with 426 (not 401/403/404).
    let response = app
        .clone()
        .oneshot(ws_request(
            &format!("/computers/{}/terminal", computer_id()),
            Some(TOKEN),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UPGRADE_REQUIRED);

    // `?token=` is accepted for clients that cannot set a header.
    let response = app
        .oneshot(ws_request(
            &format!("/computers/{}/terminal?token={TOKEN}", computer_id()),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UPGRADE_REQUIRED);
}

#[tokio::test]
async fn a_viewer_cannot_open_a_terminal() {
    let app = router(
        Role::Viewer,
        MockBackend::default().with_computer(computer_id(), "seeded", ComputerState::Ready),
    );

    let response = app
        .oneshot(ws_request(
            &format!("/computers/{}/terminal", computer_id()),
            Some(TOKEN),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_destroyed_computer_has_no_terminal() {
    let app = router(
        Role::Owner,
        MockBackend::default().with_computer(computer_id(), "gone", ComputerState::Destroyed),
    );

    let response = app
        .oneshot(ws_request(
            &format!("/computers/{}/terminal", computer_id()),
            Some(TOKEN),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn computer_stream_route_authenticates_before_upgrade() {
    let app = router(
        Role::Owner,
        MockBackend::default().with_computer(computer_id(), "seeded", ComputerState::Ready),
    );
    let response = app
        .clone()
        .oneshot(ws_request(
            &format!("/computers/{}/stream", computer_id()),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    let response = app
        .oneshot(ws_request(
            &format!("/computers/{}/stream", computer_id()),
            Some(TOKEN),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UPGRADE_REQUIRED);
}

#[tokio::test]
async fn mcp_registration_redacts_bearer_and_honours_admin_write() {
    let app = router(Role::Owner, MockBackend::default());
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/mcp-servers",
            Some(TOKEN),
            Some(json!({
                "name": "docs",
                "transport": "http",
                "endpoint": "https://mcp.example.invalid/tools",
                "bearer": "placeholder-token",
                "allowed_tools": ["search"],
                "approval_policy": "ask"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let body = body_json(response).await;
    assert_eq!(body["has_bearer"], true);
    assert!(body.get("bearer").is_none());

    let response = app
        .oneshot(request(
            "POST",
            "/mcp-servers",
            Some(TOKEN),
            Some(json!({
                "name": "denied",
                "transport": "http",
                "endpoint": "https://mcp.example.invalid/tools"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);

    let member = router(Role::Member, MockBackend::default());
    let response = member
        .oneshot(request(
            "POST",
            "/mcp-servers",
            Some(TOKEN),
            Some(json!({
                "name": "forbidden",
                "transport": "http",
                "endpoint": "https://mcp.example.invalid/tools"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn mcp_app_widget_calls_execute_allowed_auto_tools_and_surface_policy_errors() {
    let app = router(Role::Owner, MockBackend::default());
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/mcp-servers",
            Some(TOKEN),
            Some(json!({
                "name": "weather",
                "transport": "http",
                "endpoint": "https://mcp.example.invalid/tools",
                "allowed_tools": ["forecast"],
                "approval_policy": "auto"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let server = body_json(response).await;
    let server_id = server["id"].as_str().unwrap().to_owned();

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/mcp-apps/call",
            Some(TOKEN),
            Some(json!({
                "name": "mcp:weather:forecast",
                "arguments": {"city": "Shanghai"}
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let result = body_json(response).await;
    assert_eq!(result["content"][0]["text"], json!("called forecast"));
    assert_eq!(
        result["structuredContent"]["arguments"]["city"],
        json!("Shanghai")
    );

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/mcp-apps/call",
            Some(TOKEN),
            Some(json!({
                "name": "mcp:weather:delete",
                "arguments": {}
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        body_json(response).await["code"],
        json!("mcp_app_tool_forbidden")
    );

    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            &format!("/mcp-servers/{server_id}"),
            Some(TOKEN),
            Some(json!({"approval_policy": "ask"})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/mcp-apps/call",
            Some(TOKEN),
            Some(json!({
                "name": "mcp:weather:forecast",
                "arguments": {}
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        body_json(response).await["code"],
        json!("mcp_app_approval_required")
    );
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/mcp-apps/call",
            Some(TOKEN),
            Some(json!({
                "name": "mcp:weather:forecast",
                "arguments": {"city": "Shanghai"},
                "approved": true
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        body_json(response).await["content"][0]["text"],
        json!("called forecast")
    );

    let response = app
        .oneshot(request(
            "POST",
            "/mcp-apps/call",
            Some(TOKEN),
            Some(json!({
                "name": "mcp:weather:forecast",
                "arguments": []
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("invalid_mcp_app_arguments")
    );
}

#[tokio::test]
async fn mcp_oauth_start_callback_and_disconnect_work() {
    let (state, _) = state(Role::Owner, MockBackend::default());
    let app = build_router(state.clone());
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/mcp-servers",
            Some(TOKEN),
            Some(json!({
                "name": "docs",
                "transport": "http",
                "endpoint": "https://mcp.example.invalid/tools",
                "oauth_enabled": true
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let server = body_json(response).await;
    assert_eq!(server["oauth_enabled"], true);
    assert_eq!(server["oauth_connected"], false);
    let id = server["id"].as_str().unwrap();

    let start = Request::builder()
        .method("POST")
        .uri(format!("/mcp-servers/{id}/oauth/start"))
        .header("authorization", format!("Bearer {TOKEN}"))
        .header("host", "api.lanting.example")
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(start).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert!(
        body["authorization_url"]
            .as_str()
            .unwrap()
            .contains("state=test-state")
    );

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            "/mcp-servers/oauth/callback?code=test-code&state=test-state",
            None,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(body_text(response).await.contains("MCP 授权成功"));

    let response = app
        .clone()
        .oneshot(request("GET", "/mcp-servers", Some(TOKEN), None))
        .await
        .unwrap();
    let listed = body_json(response).await;
    assert_eq!(listed[0]["oauth_connected"], true);

    let other_user = UserId::new(Uuid::from_u128(0x0f0f));
    let other_servers = state
        .backend
        .list_mcp_servers(tenant_id(), space_id(), other_user)
        .await
        .unwrap();
    assert!(!other_servers[0].oauth_connected);
    let other_id: McpServerId = id.parse().unwrap();
    let other_view = state
        .backend
        .disconnect_mcp_oauth(tenant_id(), other_user, other_id)
        .await
        .unwrap();
    assert!(!other_view.oauth_connected);
    let owner_servers = state
        .backend
        .list_mcp_servers(tenant_id(), space_id(), UserId::new(Uuid::from_u128(0x0e)))
        .await
        .unwrap();
    assert!(owner_servers[0].oauth_connected);

    let response = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/mcp-servers/{id}/oauth"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await["oauth_connected"], false);

    let response = app
        .oneshot(request(
            "GET",
            "/mcp-servers/oauth/callback?code=test-code&state=wrong-state",
            None,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn mcp_multiple_oauth_accounts_can_be_managed_and_selected_per_run() {
    let app = router(
        Role::Owner,
        MockBackend::default().with_session(session_id()),
    );
    let created = app
        .clone()
        .oneshot(request(
            "POST",
            "/mcp-servers",
            Some(TOKEN),
            Some(json!({
                "name": "multi",
                "transport": "http",
                "endpoint": "https://mcp.example.invalid/multi",
                "oauth_enabled": true
            })),
        ))
        .await
        .unwrap();
    let server_id = body_json(created).await["id"].as_str().unwrap().to_owned();

    for (label, hint) in [
        ("Personal", "personal.example.invalid"),
        ("Work", "work.example.invalid"),
    ] {
        let mut start_request = request(
            "POST",
            &format!("/mcp-servers/{server_id}/oauth/start"),
            Some(TOKEN),
            Some(json!({"label": label, "account_hint": hint})),
        );
        start_request
            .headers_mut()
            .insert("host", HeaderValue::from_static("api.lanting.example"));
        let start = app.clone().oneshot(start_request).await.unwrap();
        assert_eq!(start.status(), StatusCode::OK);
        let callback = app
            .clone()
            .oneshot(request(
                "GET",
                "/mcp-servers/oauth/callback?code=test-code&state=test-state",
                None,
                None,
            ))
            .await
            .unwrap();
        assert_eq!(callback.status(), StatusCode::OK);
    }

    let listed = app
        .clone()
        .oneshot(request("GET", "/mcp-servers", Some(TOKEN), None))
        .await
        .unwrap();
    let listed = body_json(listed).await;
    let connections = listed[0]["oauth_connections"].as_array().unwrap();
    assert_eq!(connections.len(), 2);
    assert_eq!(connections[0]["label"], json!("Personal"));
    assert_eq!(connections[0]["is_default"], true);
    assert_eq!(connections[1]["label"], json!("Work"));
    let personal_id = connections[0]["id"].as_str().unwrap().to_owned();
    let work_id = connections[1]["id"].as_str().unwrap().to_owned();

    let selected = app
        .clone()
        .oneshot(request(
            "PUT",
            &format!("/mcp-servers/{server_id}/oauth/{work_id}/default"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(selected.status(), StatusCode::OK);
    assert_eq!(
        body_json(selected).await["oauth_default_connection_id"],
        json!(work_id)
    );

    let run = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/runs", session_id()),
            Some(TOKEN),
            Some(json!({
                "input": {"type": "text", "text": "use work"},
                "mcp_accounts": [{
                    "server_id": server_id,
                    "connection_id": work_id
                }]
            })),
        ))
        .await
        .unwrap();
    assert_eq!(run.status(), StatusCode::CREATED);

    let removed = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/mcp-servers/{server_id}/oauth/{personal_id}"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(removed.status(), StatusCode::OK);
    let removed = body_json(removed).await;
    assert_eq!(removed["oauth_connections"].as_array().unwrap().len(), 1);
    assert_eq!(removed["oauth_connections"][0]["label"], json!("Work"));
}

#[tokio::test]
async fn github_connection_can_be_validated_replaced_and_disconnected() {
    let app = router(Role::Owner, MockBackend::default());
    let initial = app
        .clone()
        .oneshot(request("GET", "/github/connection", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(initial.status(), StatusCode::OK);
    assert_eq!(body_json(initial).await["connected"], json!(false));

    let rejected = app
        .clone()
        .oneshot(request(
            "PUT",
            "/github/connection",
            Some(TOKEN),
            Some(json!({"token": "invalid-token"})),
        ))
        .await
        .unwrap();
    assert_eq!(rejected.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(rejected).await["code"],
        json!("github_token_rejected")
    );

    let connected = app
        .clone()
        .oneshot(request(
            "PUT",
            "/github/connection",
            Some(TOKEN),
            Some(json!({"token": "placeholder-github-token"})),
        ))
        .await
        .unwrap();
    assert_eq!(connected.status(), StatusCode::OK);
    let connected = body_json(connected).await;
    assert_eq!(connected["connected"], json!(true));
    assert_eq!(connected["login"], json!("mock-github-user"));

    let disconnected = app
        .clone()
        .oneshot(request("DELETE", "/github/connection", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(disconnected.status(), StatusCode::OK);
    assert_eq!(body_json(disconnected).await["connected"], json!(false));
}

#[tokio::test]
async fn gitlab_connection_can_be_validated_replaced_and_disconnected() {
    let app = router(Role::Owner, MockBackend::default());
    let initial = app
        .clone()
        .oneshot(request("GET", "/gitlab/connection", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(initial.status(), StatusCode::OK);
    assert_eq!(body_json(initial).await["connected"], json!(false));

    let rejected = app
        .clone()
        .oneshot(request(
            "PUT",
            "/gitlab/connection",
            Some(TOKEN),
            Some(json!({"token": "invalid-token"})),
        ))
        .await
        .unwrap();
    assert_eq!(rejected.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(rejected).await["code"],
        json!("gitlab_token_rejected")
    );

    let connected = app
        .clone()
        .oneshot(request(
            "PUT",
            "/gitlab/connection",
            Some(TOKEN),
            Some(json!({"token": "placeholder-gitlab-token"})),
        ))
        .await
        .unwrap();
    assert_eq!(connected.status(), StatusCode::OK);
    let connected = body_json(connected).await;
    assert_eq!(connected["connected"], json!(true));
    assert_eq!(connected["login"], json!("mock-gitlab-user"));

    let disconnected = app
        .clone()
        .oneshot(request("DELETE", "/gitlab/connection", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(disconnected.status(), StatusCode::OK);
    assert_eq!(body_json(disconnected).await["connected"], json!(false));
}

#[tokio::test]
async fn managed_mcp_hooks_can_be_validated_updated_and_deleted() {
    let app = router(Role::Owner, MockBackend::default());
    let initial = app
        .clone()
        .oneshot(request("GET", "/hooks", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(initial.status(), StatusCode::OK);
    assert!(body_json(initial).await.as_array().unwrap().is_empty());

    let invalid = app
        .clone()
        .oneshot(request(
            "POST",
            "/hooks",
            Some(TOKEN),
            Some(json!({
                "name": "bad-policy",
                "event": "PreToolUse",
                "matcher": "[",
                "server_name": "scanner",
                "tool_name": "scan"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(invalid).await["code"],
        json!("invalid_hook_matcher")
    );

    let created = app
        .clone()
        .oneshot(request(
            "POST",
            "/hooks",
            Some(TOKEN),
            Some(json!({
                "name": "shell-policy",
                "event": "PreToolUse",
                "matcher": "^Bash$",
                "server_name": "scanner",
                "tool_name": "scan_command",
                "input_template": {"command": "${tool_input.command}"},
                "timeout_secs": 30
            })),
        ))
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let created = body_json(created).await;
    let id = created["id"].as_str().unwrap().to_owned();
    assert_eq!(created["handler_type"], json!("mcp_tool"));
    assert_eq!(created["server_name"], json!("scanner"));
    assert_eq!(created["tool_name"], json!("scan_command"));
    assert_eq!(created["command"], Value::Null);
    assert_eq!(created["enabled"], json!(true));

    let updated = app
        .clone()
        .oneshot(request(
            "PUT",
            &format!("/hooks/{id}"),
            Some(TOKEN),
            Some(json!({
                "name": "shell-policy",
                "event": "PreToolUse",
                "matcher": "computer_.*",
                "server_name": "scanner",
                "tool_name": "scan_command",
                "input_template": {"command": "${tool_input.command}"},
                "timeout_secs": 45,
                "enabled": false
            })),
        ))
        .await
        .unwrap();
    assert_eq!(updated.status(), StatusCode::OK);
    let updated = body_json(updated).await;
    assert_eq!(updated["enabled"], json!(false));
    assert_eq!(updated["timeout_secs"], json!(45));

    let deleted = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/hooks/{id}"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(deleted.status(), StatusCode::NO_CONTENT);
    let listed = app
        .oneshot(request("GET", "/hooks", Some(TOKEN), None))
        .await
        .unwrap();
    assert!(body_json(listed).await.as_array().unwrap().is_empty());
}

#[tokio::test]
async fn managed_command_hooks_validate_and_preserve_command_target() {
    let app = router(Role::Owner, MockBackend::default());
    let missing_command = app
        .clone()
        .oneshot(request(
            "POST",
            "/hooks",
            Some(TOKEN),
            Some(json!({
                "name": "bad-command",
                "event": "UserPromptSubmit",
                "handler_type": "command"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(missing_command.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(missing_command).await["code"],
        json!("invalid_hook_command")
    );

    let invalid_handler = app
        .clone()
        .oneshot(request(
            "POST",
            "/hooks",
            Some(TOKEN),
            Some(json!({
                "name": "bad-handler",
                "event": "UserPromptSubmit",
                "handler_type": "prompt",
                "command": "true"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(invalid_handler.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(invalid_handler).await["code"],
        json!("invalid_hook_handler_type")
    );

    let created = app
        .clone()
        .oneshot(request(
            "POST",
            "/hooks",
            Some(TOKEN),
            Some(json!({
                "name": "prompt-policy",
                "event": "UserPromptSubmit",
                "handler_type": "command",
                "command": "jq -e '.prompt | length > 0'",
                "timeout_secs": 120
            })),
        ))
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let created = body_json(created).await;
    assert_eq!(created["handler_type"], json!("command"));
    assert_eq!(created["command"], json!("jq -e '.prompt | length > 0'"));
    assert_eq!(created["server_name"], Value::Null);
    assert_eq!(created["tool_name"], Value::Null);
    assert_eq!(created["timeout_secs"], json!(120));
}

#[tokio::test]
async fn skill_markdown_import_and_team_template_install_work() {
    let app = router(Role::Owner, MockBackend::default());
    let mut zip_bytes = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut zip_bytes);
        writer
            .start_file(
                "zip-demo/SKILL.md",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        std::io::Write::write_all(
            &mut writer,
            b"---\nname: zip-demo\ndescription: ZIP skill\nversion: 1.0.0\n---\nUse the ZIP skill.",
        )
        .unwrap();
        writer.finish().unwrap();
    }
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/skills/import",
            Some(TOKEN),
            Some(json!({
                "markdown": "---\nname: demo\ndescription: Demo skill\nversion: 1.0.0\n---\nUse it carefully."
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let imported = body_json(response).await;
    assert_eq!(imported[0]["name"], "demo");

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/skills/import",
            Some(TOKEN),
            Some(json!({
                "zip_base64": base64::engine::general_purpose::STANDARD.encode(zip_bytes.into_inner()),
                "zip_name": "skills.zip"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let imported = body_json(response).await;
    assert_eq!(imported[0]["name"], "zip-demo");

    let response = app
        .clone()
        .oneshot(request("GET", "/skills", Some(TOKEN), None))
        .await
        .unwrap();
    let listed = body_json(response).await;
    assert_eq!(listed.as_array().unwrap().len(), 2);

    let response = app
        .oneshot(request(
            "POST",
            "/agent-templates/research-team/install",
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let agents = body_json(response).await;
    assert_eq!(agents.as_array().unwrap().len(), 4);
}

#[tokio::test]
async fn skill_metadata_and_instructions_can_be_edited() {
    let app = router(Role::Owner, MockBackend::default());
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/skills/import",
            Some(TOKEN),
            Some(json!({
                "markdown": "---\nname: demo\ndescription: Demo skill\nversion: 1.0.0\n---\nUse it carefully."
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let imported = body_json(response).await;
    let skill_id = imported[0]["id"].as_str().unwrap().to_owned();

    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            &format!("/skills/{skill_id}"),
            Some(TOKEN),
            Some(json!({
                "name": "demo-v2",
                "description": "Updated skill",
                "version": "2.0.0",
                "body": "New instructions",
                "enabled": false
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let updated = body_json(response).await;
    assert_eq!(updated["name"], json!("demo-v2"));
    assert_eq!(updated["description"], json!("Updated skill"));
    assert_eq!(updated["version"], json!("2.0.0"));
    assert_eq!(updated["body"], json!("New instructions"));
    assert_eq!(updated["enabled"], json!(false));

    let response = app
        .clone()
        .oneshot(request("GET", "/skills", Some(TOKEN), None))
        .await
        .unwrap();
    let listed = body_json(response).await;
    assert_eq!(listed[0]["name"], json!("demo-v2"));
    assert_eq!(listed[0]["enabled"], json!(false));

    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            &format!("/skills/{skill_id}"),
            Some(TOKEN),
            Some(json!({"name": "  "})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("invalid_skill_name")
    );

    let missing = Uuid::from_u128(0xdead_beef);
    let response = app
        .oneshot(request(
            "PATCH",
            &format!("/skills/{missing}"),
            Some(TOKEN),
            Some(json!({"enabled": true})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn space_model_allowlist_filters_catalogue_and_guards_runs() {
    let app = router(
        Role::Owner,
        MockBackend::default().with_session(session_id()),
    );
    for provider in ["openai", "anthropic"] {
        let response = app
            .clone()
            .oneshot(request(
                "POST",
                "/credentials",
                Some(TOKEN),
                Some(json!({"provider": provider, "api_key": "test-key"})),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
    }
    let allowed = format!("credential:{}:gpt-4o", credential_id());
    let disallowed = format!("credential:{}:claude-sonnet-4-5", credential_id());
    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            "/space/settings",
            Some(TOKEN),
            Some(json!({"allowed_models": [allowed]})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let response = app
        .clone()
        .oneshot(request("GET", "/models", Some(TOKEN), None))
        .await
        .unwrap();
    let models = body_json(response).await;
    assert_eq!(models.as_array().unwrap().len(), 1);
    assert_eq!(models[0]["id"], "gpt-4o");

    let response = app
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/runs", session_id()),
            Some(TOKEN),
            Some(json!({
                "input": {"type": "text", "text": "hello"},
                "model": disallowed
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn workspace_defaults_persist_and_require_an_allowed_model() {
    let app = router(Role::Owner, MockBackend::default());
    for provider in ["openai", "anthropic"] {
        let response = app
            .clone()
            .oneshot(request(
                "POST",
                "/credentials",
                Some(TOKEN),
                Some(json!({"provider": provider, "api_key": "test-key"})),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
    }
    let default_model = format!("credential:{}:gpt-4o", credential_id());
    let other_model = format!("credential:{}:claude-sonnet-4-5", credential_id());

    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            "/space/settings",
            Some(TOKEN),
            Some(json!({
                "allowed_models": [default_model.clone()],
                "default_model": default_model.clone(),
                "workspace_instructions": "  Use approved terminology.  "
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let settings = body_json(response).await;
    assert_eq!(settings["default_model"], json!(default_model));
    assert_eq!(
        settings["workspace_instructions"],
        json!("Use approved terminology.")
    );

    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            "/space/settings",
            Some(TOKEN),
            Some(json!({"default_model": other_model.clone()})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("default_model_not_allowed")
    );

    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            "/space/settings",
            Some(TOKEN),
            Some(json!({"allowed_models": [other_model]})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("default_model_not_allowed")
    );

    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            "/space/settings",
            Some(TOKEN),
            Some(json!({"workspace_instructions": "x".repeat(8001)})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("invalid_workspace_instructions")
    );

    let response = app
        .oneshot(request(
            "PATCH",
            "/space/settings",
            Some(TOKEN),
            Some(json!({
                "default_model": null,
                "workspace_instructions": ""
            })),
        ))
        .await
        .unwrap();
    let settings = body_json(response).await;
    assert_eq!(settings["default_model"], Value::Null);
    assert_eq!(settings["workspace_instructions"], json!(""));
}

#[tokio::test]
async fn legal_hold_protects_data_and_compliance_export_supports_formats() {
    let message_id = MessageId::new(Uuid::from_u128(0x9a11));
    let backend = MockBackend::default()
        .with_session(session_id())
        .with_messages(vec![Message {
            id: message_id,
            session_id: session_id(),
            role: lanting_types::Role::User,
            parts: vec![Part::Text {
                text: "privileged investigation needle".to_owned(),
            }],
            run_id: None,
            created_at: timestamp(),
        }]);
    let app = router(Role::Owner, backend);

    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            "/space/settings",
            Some(TOKEN),
            Some(json!({
                "legal_hold": true,
                "legal_hold_reason": "Case 2026-42"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let settings = body_json(response).await;
    assert_eq!(settings["legal_hold"], true);
    assert_eq!(settings["legal_hold_reason"], "Case 2026-42");
    assert!(settings["legal_hold_updated_at"].is_string());

    let response = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/sessions/{}", session_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(body_json(response).await["code"], "legal_hold");

    let response = app
        .clone()
        .oneshot(request("DELETE", "/me", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(body_json(response).await["code"], "legal_hold");

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            "/compliance/conversations?q=needle&limit=10",
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let result = body_json(response).await;
    assert_eq!(result["legal_hold"], true);
    assert_eq!(result["total_results"], 1);
    assert_eq!(
        result["conversations"][0]["messages"][0]["id"],
        message_id.to_string()
    );

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            "/compliance/export?format=jsonl&q=needle",
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()["content-type"],
        "application/x-ndjson; charset=utf-8"
    );
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let jsonl = String::from_utf8(body.to_vec()).unwrap();
    assert!(jsonl.contains(&session_id().to_string()));
    assert!(jsonl.contains("privileged investigation needle"));

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            "/compliance/export?format=csv&q=needle",
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()["content-type"],
        "text/csv; charset=utf-8"
    );
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let csv = String::from_utf8(body.to_vec()).unwrap();
    assert!(csv.contains("conversation_id,conversation_title"));
    assert!(csv.contains("privileged investigation needle"));

    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            "/space/settings",
            Some(TOKEN),
            Some(json!({"legal_hold": false})),
        ))
        .await
        .unwrap();
    assert_eq!(body_json(response).await["legal_hold"], false);

    let response = app
        .oneshot(request(
            "DELETE",
            &format!("/sessions/{}", session_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn compliance_search_requires_an_audit_reader() {
    let response = router(Role::Member, MockBackend::default())
        .oneshot(request(
            "GET",
            "/compliance/conversations",
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn space_retention_policy_can_be_set_and_cleared() {
    let app = router(Role::Owner, MockBackend::default());
    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            "/space/settings",
            Some(TOKEN),
            Some(json!({"allowed_models": [], "retention_days": 30})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await["retention_days"], json!(30));

    let response = app
        .clone()
        .oneshot(request("GET", "/space/settings", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(body_json(response).await["retention_days"], json!(30));

    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            "/space/settings",
            Some(TOKEN),
            Some(json!({"allowed_models": [], "retention_days": null})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(body_json(response).await["retention_days"].is_null());

    let response = app
        .oneshot(request(
            "PATCH",
            "/space/settings",
            Some(TOKEN),
            Some(json!({"allowed_models": [], "retention_days": 0})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("invalid_retention_days")
    );
}

#[tokio::test]
async fn workspace_ip_allowlist_blocks_disallowed_clients_and_spoofed_headers() {
    let state = AppState::new(
        Arc::new(MockBackend::default()),
        auth_state(Role::Owner),
        None,
        Arc::new(CancelRegistry::memory()),
    )
    .with_trusted_proxy_cidrs(
        crate::network_policy::parse_trusted_proxy_cidrs("10.0.0.0/8").unwrap(),
    );
    let app = build_router(state);

    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            "/space/settings",
            Some(TOKEN),
            Some(json!({"allowed_ip_cidrs": ["0.0.0.0/0"]})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("invalid_ip_allowlist")
    );

    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            "/space/settings",
            Some(TOKEN),
            Some(json!({
                "allowed_ip_cidrs": [
                    "203.0.113.9/24",
                    "203.0.113.10",
                    "2001:db8::/32",
                    "203.0.113.0/24"
                ]
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        body_json(response).await["allowed_ip_cidrs"],
        json!(["203.0.113.0/24", "203.0.113.10/32", "2001:db8::/32"])
    );

    let response = app
        .clone()
        .oneshot(request("GET", "/space/settings", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(body_json(response).await["code"], json!("ip_not_allowed"));

    let response = app
        .clone()
        .oneshot(request_from_peer(
            "GET",
            "/space/settings",
            Some(TOKEN),
            None,
            "10.0.0.2".parse().unwrap(),
            Some("198.51.100.1, 203.0.113.42, 10.0.0.3"),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let response = app
        .clone()
        .oneshot(request_from_peer(
            "GET",
            "/space/settings",
            Some(TOKEN),
            None,
            "10.0.0.2".parse().unwrap(),
            Some("203.0.113.42, 198.51.100.1"),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let response = app
        .clone()
        .oneshot(request_from_peer(
            "GET",
            "/space/settings",
            Some(TOKEN),
            None,
            "198.51.100.1".parse().unwrap(),
            Some("203.0.113.42"),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let response = app
        .clone()
        .oneshot(request_from_peer(
            "GET",
            "/space/settings",
            Some(TOKEN),
            None,
            "10.0.0.2".parse().unwrap(),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let response = app
        .clone()
        .oneshot(request_from_peer(
            "PATCH",
            "/space/settings",
            Some(TOKEN),
            Some(json!({"allowed_ip_cidrs": []})),
            "10.0.0.2".parse().unwrap(),
            Some("203.0.113.42"),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        body_json(response).await["allowed_ip_cidrs"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    let response = app
        .oneshot(request("GET", "/space/settings", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn audit_webhook_streaming_configures_secrets_and_queues_test_events() {
    let backend = Arc::new(MockBackend::default());
    let app = build_router(AppState::new(
        backend.clone(),
        auth_state(Role::Owner),
        None,
        Arc::new(CancelRegistry::memory()),
    ));

    let response = app
        .clone()
        .oneshot(request("GET", "/space/audit-webhook", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await["configured"], json!(false));

    let response = app
        .clone()
        .oneshot(request(
            "PUT",
            "/space/audit-webhook",
            Some(TOKEN),
            Some(json!({
                "enabled": true,
                "url": "http://siem.example.com/audit"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("invalid_audit_webhook_url")
    );

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/space/audit-webhook/rotate-secret",
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);

    let response = app
        .clone()
        .oneshot(request(
            "PUT",
            "/space/audit-webhook",
            Some(TOKEN),
            Some(json!({
                "enabled": true,
                "url": "https://siem.example.invalid/audit"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let configured = body_json(response).await;
    assert_eq!(configured["configured"], json!(true));
    assert_eq!(configured["enabled"], json!(true));
    assert_eq!(
        configured["endpoint"],
        json!("https://siem.example.invalid/audit")
    );
    let first_secret = configured["secret"].as_str().unwrap().to_owned();
    assert!(first_secret.starts_with("lanting_whsec_"));

    let response = app
        .clone()
        .oneshot(request("GET", "/space/audit-webhook", Some(TOKEN), None))
        .await
        .unwrap();
    let current = body_json(response).await;
    assert_eq!(current["secret_configured"], json!(true));
    assert!(current.get("secret").is_none());

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/space/audit-webhook/rotate-secret",
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let rotated = body_json(response).await;
    let second_secret = rotated["secret"].as_str().unwrap();
    assert!(second_secret.starts_with("lanting_whsec_"));
    assert_ne!(second_secret, first_secret);

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/space/audit-webhook/test",
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let events = backend.audit_events.lock().unwrap();
    assert!(
        events
            .iter()
            .any(|event| event.action == "audit_webhook.update")
    );
    assert!(
        events
            .iter()
            .any(|event| event.action == "audit_webhook.secret.rotate")
    );
    assert!(
        events
            .iter()
            .any(|event| event.action == "audit_webhook.test")
    );
}

#[tokio::test]
async fn run_tree_returns_the_root_node() {
    let app = router(
        Role::Viewer,
        MockBackend::default().with_run(run_id(), session_id()),
    );
    let response = app
        .oneshot(request(
            "GET",
            &format!("/runs/{}/tree", run_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body.as_array().unwrap().len(), 1);
    assert_eq!(body[0]["id"], run_id().to_string());
}

#[tokio::test]
async fn desktop_playback_page_authenticates_and_detects_webcodecs() {
    let id = computer_id();
    let app = router(
        Role::Viewer,
        MockBackend::default().with_computer(id, "desktop", ComputerState::Ready),
    );
    let response = app
        .oneshot(request(
            "GET",
            &format!("/computers/{id}/desktop"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let html = String::from_utf8(body.to_vec()).unwrap();
    assert!(html.contains("VideoDecoder"));
    assert!(html.contains("image/jpeg"));
    assert!(html.contains(&id.to_string()));
}

#[tokio::test]
async fn saml_sso_login_exchange_and_replay_protection_work() {
    use base64::Engine as _;
    use samael::prelude::*;

    const SP_ENTITY: &str = "https://lanting.example.test/auth/saml/metadata";
    const SP_ACS: &str = "https://lanting.example.test/auth/saml/acs";
    const IDP_ENTITY: &str = "https://idp.example.test";
    const IDP_SSO: &str = "https://idp.example.test/sso";

    let idp = IdentityProvider::with_self_signed(
        PrivateKey::generate(KeySpec::Rsa2048).expect("generate IdP key"),
        &CertificateParams::new(IDP_ENTITY, 365),
    )
    .expect("self-signed IdP");
    let metadata = format!(
        r#"<md:EntityDescriptor xmlns:md="urn:oasis:names:tc:SAML:2.0:metadata" entityID="{IDP_ENTITY}">
  <md:IDPSSODescriptor protocolSupportEnumeration="urn:oasis:names:tc:SAML:2.0:protocol">
    <md:KeyDescriptor use="signing">
      <ds:KeyInfo xmlns:ds="http://www.w3.org/2000/09/xmldsig#">
        <ds:X509Data><ds:X509Certificate>{}</ds:X509Certificate></ds:X509Data>
      </ds:KeyInfo>
    </md:KeyDescriptor>
    <md:SingleSignOnService Binding="urn:oasis:names:tc:SAML:2.0:bindings:HTTP-Redirect" Location="{IDP_SSO}"/>
  </md:IDPSSODescriptor>
</md:EntityDescriptor>"#,
        idp.certificate().to_base64()
    );
    let saml = SamlConfig::new(
        SP_ENTITY,
        SP_ACS,
        tenant_id(),
        "email",
        "displayName",
        metadata,
        "gateway-saml-session-secret-32-bytes",
    )
    .expect("SAML config");
    let auth = AuthState::new(AuthConfig {
        token: TOKEN.to_owned(),
        tenant_id: tenant_id(),
        space_id: space_id(),
        user_id: UserId::new(Uuid::from_u128(0x0e)),
        role: Role::Owner,
        generated: GeneratedIds::default(),
        oidc: None,
        saml: Some(saml),
    })
    .with_principal_resolver(Arc::new(SamlTestResolver));
    let backend = Arc::new(MockBackend::default());
    let app = build_router(AppState::new(
        backend.clone(),
        auth,
        None,
        Arc::new(CancelRegistry::memory()),
    ));

    let response = app
        .clone()
        .oneshot(request("GET", "/auth/config", None, None))
        .await
        .unwrap();
    let config = body_json(response).await;
    assert_eq!(config["mode"], json!("saml"));
    assert_eq!(config["saml"]["login_path"], json!("/auth/saml/login"));

    let response = app
        .clone()
        .oneshot(request("GET", "/auth/saml/metadata", None, None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let metadata_xml = body_text(response).await;
    assert!(metadata_xml.contains(SP_ENTITY));
    assert!(metadata_xml.contains(SP_ACS));

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            "/auth/saml/login?redirect_uri=https%3A%2F%2Fevil.example%2Fcallback&state=client-state-123456",
            None,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("invalid_saml_redirect_uri")
    );

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            "/auth/saml/login?redirect_uri=lanting%3A%2F%2Fauth%2Fcallback&state=client-state-123456",
            None,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FOUND);
    let location = response
        .headers()
        .get(axum::http::header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    assert!(location.starts_with(IDP_SSO));
    let login_url = url::Url::parse(&location).unwrap();
    let relay_state = login_url
        .query_pairs()
        .find_map(|(key, value)| (key == "RelayState").then(|| value.into_owned()))
        .expect("RelayState");
    let pending = backend
        .saml_requests
        .lock()
        .unwrap()
        .get(&relay_state)
        .cloned()
        .expect("pending SAML request");
    assert_eq!(pending.redirect_uri, "lanting://auth/callback");
    assert_eq!(pending.client_state, "client-state-123456");

    let attributes = [
        ResponseAttribute::new("email", "saml.user@example.invalid"),
        ResponseAttribute::new("displayName", "SAML User"),
    ];
    let params = AuthnResponseParams::new(IDP_ENTITY, SP_ENTITY, SP_ACS, "saml-subject")
        .in_response_to(&pending.request_id)
        .attributes(&attributes)
        .signing(ResponseSigning::ResponseAndAssertion);
    let signed = idp
        .sign_authn_response(&params)
        .expect("sign SAML response");
    let encoded = base64::engine::general_purpose::STANDARD.encode(signed.as_bytes());
    let form = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("SAMLResponse", &encoded)
        .append_pair("RelayState", &relay_state)
        .finish();
    let acs = Request::builder()
        .method("POST")
        .uri("/auth/saml/acs")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Body::from(form))
        .unwrap();
    let response = app.clone().oneshot(acs).await.unwrap();
    assert_eq!(response.status(), StatusCode::FOUND);
    let callback = response
        .headers()
        .get(axum::http::header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let callback = url::Url::parse(&callback).unwrap();
    assert_eq!(callback.scheme(), "lanting");
    let code = callback
        .query_pairs()
        .find_map(|(key, value)| (key == "saml_code").then(|| value.into_owned()))
        .expect("saml_code");
    assert_eq!(
        callback
            .query_pairs()
            .find_map(|(key, value)| (key == "state").then(|| value.into_owned()))
            .as_deref(),
        Some("client-state-123456")
    );

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/auth/saml/exchange",
            None,
            Some(json!({ "code": code })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let token = body_json(response).await["access_token"]
        .as_str()
        .unwrap()
        .to_owned();

    let response = app
        .clone()
        .oneshot(request("GET", "/me", Some(&token), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        body_json(response).await["email"],
        json!("saml.user@example.invalid")
    );

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/auth/saml/exchange",
            None,
            Some(json!({ "code": code })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    let response = app
        .oneshot(request(
            "POST",
            "/auth/saml/exchange",
            None,
            Some(json!({ "code": "f".repeat(64) })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn workspace_and_invitation_routes_cover_the_team_lifecycle() {
    let app = router(Role::Owner, MockBackend::default());
    let response = app
        .clone()
        .oneshot(request("GET", "/auth/config", None, None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let auth_config = body_json(response).await;
    assert_eq!(auth_config["mode"], "dev");
    assert_eq!(auth_config["features"]["experimental"], true);

    let response = app
        .clone()
        .oneshot(request("GET", "/me", Some(TOKEN), None))
        .await
        .unwrap();
    let me = body_json(response).await;
    assert_eq!(me["email"], "owner@example.invalid");
    assert_eq!(me["memberships"].as_array().unwrap().len(), 1);

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/spaces",
            Some(TOKEN),
            Some(json!({"name": "Research"})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(body_json(response).await["role"], "owner");

    let response = app
        .clone()
        .oneshot(request("GET", "/members", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(body_json(response).await.as_array().unwrap().len(), 1);

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/invitations",
            Some(TOKEN),
            Some(json!({"email": "new.member@example.invalid", "role": "member"})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let created = body_json(response).await;
    assert_eq!(created["invitation"]["email"], "new.member@example.invalid");
    let token = created["token"].as_str().unwrap();

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/invitations/{token}/accept"),
            Some(TOKEN),
            Some(json!({})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        body_json(response).await["memberships"]
            .as_array()
            .unwrap()
            .len(),
        3
    );

    let response = app
        .oneshot(request("GET", "/audit-events", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(!body_json(response).await.as_array().unwrap().is_empty());
}

#[tokio::test]
async fn members_and_viewers_cannot_manage_workspace_members() {
    let member = router(Role::Member, MockBackend::default());
    let response = member
        .oneshot(request(
            "POST",
            "/invitations",
            Some(TOKEN),
            Some(json!({"email": "member@example.invalid", "role": "member"})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let admin = router(Role::Admin, MockBackend::default());
    let response = admin
        .oneshot(request(
            "POST",
            "/invitations",
            Some(TOKEN),
            Some(json!({"email": "owner@example.invalid", "role": "owner"})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let viewer = router(Role::Viewer, MockBackend::default());
    let response = viewer
        .oneshot(request("GET", "/audit-events", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn audit_events_export_filters_and_renders_json_or_csv() {
    let backend = MockBackend::default();
    for (action, resource) in [("space.update", "space"), ("member.invite", "member")] {
        backend.audit_events.lock().unwrap().push(AuditEventView {
            id: 1,
            user_id: Some(UserId::new(Uuid::from_u128(0x0e))),
            action: action.to_owned(),
            resource: resource.to_owned(),
            metadata: json!({"note": "a,b"}),
            created_at: timestamp(),
        });
    }
    let app = router(Role::Owner, backend);

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            "/audit-events/export?format=json&action=space.update",
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let exported = body_json(response).await;
    assert_eq!(exported.as_array().unwrap().len(), 1);
    assert_eq!(exported[0]["action"], json!("space.update"));

    let response = app
        .oneshot(request(
            "GET",
            "/audit-events/export?format=csv&action=member.invite",
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let csv = body_text(response).await;
    assert!(csv.starts_with("id,created_at,user_id,action,resource,metadata"));
    assert!(csv.contains("member.invite"));
    assert!(csv.contains("\"{\"\"note\"\":\"\"a,b\"\"}\""));
}

#[test]
fn experimental_feature_flag_defaults_on_and_parses_false_values() {
    use crate::routes::parse_feature_flag;

    assert!(parse_feature_flag(None));
    assert!(parse_feature_flag(Some("true")));
    assert!(!parse_feature_flag(Some("false")));
    assert!(!parse_feature_flag(Some("0")));
    assert!(!parse_feature_flag(Some(" off ")));
}

#[tokio::test]
async fn temporary_chats_are_hidden_and_cannot_be_shared() {
    let app = router(Role::Owner, MockBackend::default());
    let created = app
        .clone()
        .oneshot(request(
            "POST",
            "/sessions",
            Some(TOKEN),
            Some(json!({"title": "scratch", "temporary": true})),
        ))
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let created = body_json(created).await;
    assert_eq!(created["temporary"], json!(true));
    let id = created["id"].as_str().unwrap();

    let listed = app
        .clone()
        .oneshot(request("GET", "/sessions", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(listed.status(), StatusCode::OK);
    assert_eq!(body_json(listed).await, json!([]));

    let share = app
        .oneshot(request(
            "POST",
            &format!("/sessions/{id}/shares"),
            Some(TOKEN),
            Some(json!({})),
        ))
        .await
        .unwrap();
    assert_eq!(share.status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn session_search_matches_persisted_message_text() {
    let message_id = MessageId::new(Uuid::from_u128(0x411));
    let backend = MockBackend::default()
        .with_session(session_id())
        .with_messages(vec![Message {
            id: message_id,
            session_id: session_id(),
            role: lanting_types::Role::User,
            parts: vec![Part::Text {
                text: "the hidden needle is in this message".to_owned(),
            }],
            run_id: None,
            created_at: timestamp(),
        }]);
    let response = router(Role::Viewer, backend)
        .oneshot(request(
            "GET",
            "/sessions/search?q=needle",
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body.as_array().unwrap().len(), 1);
    assert_eq!(body[0]["id"], json!(session_id().to_string()));
}

#[tokio::test]
async fn workspace_search_groups_chats_projects_pages_files_and_knowledge() {
    let artifact_id = Uuid::from_u128(0x421);
    let file_id = UserFileId::new(Uuid::from_u128(0x422));
    let backend = MockBackend::default()
        .with_session(session_id())
        .with_messages(vec![Message {
            id: MessageId::new(Uuid::from_u128(0x420)),
            session_id: session_id(),
            role: lanting_types::Role::User,
            parts: vec![Part::Text {
                text: "the needle is in this chat".to_owned(),
            }],
            run_id: None,
            created_at: timestamp(),
        }])
        .with_project(project_id(), "Needle project")
        .with_document(document_id(), "Needle guide");
    backend.artifacts.lock().unwrap().push(ArtifactView {
        id: artifact_id,
        session_id: session_id(),
        run_id: None,
        message_id: None,
        title: "Needle notes".to_owned(),
        kind: "document".to_owned(),
        language: "markdown".to_owned(),
        content: "notes".to_owned(),
        version: 1,
        created_at: timestamp(),
        updated_at: timestamp(),
    });
    backend.user_files.lock().unwrap().push(UserFileView {
        id: file_id,
        name: "needle.txt".to_owned(),
        mime: "text/plain".to_owned(),
        kind: "text".to_owned(),
        byte_size: 12,
        created_at: timestamp(),
        object_key: "needle.txt".to_owned(),
    });
    let backend = backend.with_hit(SearchHitView {
        chunk_id: chunk_id(),
        document_id: document_id(),
        document_name: "Needle guide".to_owned(),
        content: "a needle chunk".to_owned(),
        page: Some(2),
        char_offset: 0,
        score: 1.0,
    });

    let app = router(Role::Viewer, backend);
    let response = app
        .clone()
        .oneshot(request(
            "GET",
            "/search?q=needle&limit=5",
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["query"], json!("needle"));
    assert_eq!(body["sessions"][0]["id"], json!(session_id().to_string()));
    assert_eq!(body["projects"][0]["name"], json!("Needle project"));
    assert_eq!(body["artifacts"][0]["id"], json!(artifact_id.to_string()));
    assert_eq!(body["files"][0]["id"], json!(file_id.to_string()));
    assert_eq!(body["documents"][0]["id"], json!(document_id().to_string()));
    assert_eq!(body["knowledge"][0]["document_name"], json!("Needle guide"));

    let empty = app
        .clone()
        .oneshot(request("GET", "/search?q=", Some(TOKEN), None))
        .await
        .unwrap();
    let empty = body_json(empty).await;
    assert_eq!(empty["sessions"], json!([]));
    assert_eq!(empty["projects"], json!([]));
    assert_eq!(empty["knowledge"], json!([]));

    let too_long = app
        .oneshot(request(
            "GET",
            &format!("/search?q={}", "a".repeat(201)),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(too_long.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(too_long).await["code"],
        json!("invalid_search_query")
    );
}

#[tokio::test]
async fn run_attachments_accept_text_and_images_and_validate_types() {
    let app = router(
        Role::Owner,
        MockBackend::default().with_session(session_id()),
    );
    let accepted = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/runs", session_id()),
            Some(TOKEN),
            Some(json!({
                "input": {"type": "text", "text": ""},
                "attachments": [
                    {"type": "text", "name": "notes.md", "mime": "text/markdown", "text": "hello"},
                    {"type": "image", "name": "photo.png", "mime": "image/png", "url": "data:image/png;base64,AAAA"}
                ]
            })),
        ))
        .await
        .unwrap();
    assert_eq!(accepted.status(), StatusCode::CREATED);

    let rejected = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/runs", session_id()),
            Some(TOKEN),
            Some(json!({
                "input": {"type": "text", "text": "read this"},
                "attachments": [
                    {"type": "text", "name": "binary.bin", "mime": "application/octet-stream", "text": "x"}
                ]
            })),
        ))
        .await
        .unwrap();
    assert_eq!(rejected.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(rejected).await["code"],
        json!("unsupported_attachment_type")
    );

    let too_many = app
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/runs", session_id()),
            Some(TOKEN),
            Some(json!({
                "input": {"type": "text", "text": "many"},
                "attachments": (0..9).map(|index| json!({
                    "type": "text",
                    "name": format!("{index}.txt"),
                    "mime": "text/plain",
                    "text": "x"
                })).collect::<Vec<_>>()
            })),
        ))
        .await
        .unwrap();
    assert_eq!(too_many.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(too_many).await["code"],
        json!("too_many_attachments")
    );
}

#[tokio::test]
async fn branches_and_message_feedback_roundtrip() {
    let user_message = MessageId::new(Uuid::from_u128(0x501));
    let assistant_message = MessageId::new(Uuid::from_u128(0x502));
    let backend = MockBackend::default()
        .with_session(session_id())
        .with_messages(vec![
            Message {
                id: user_message,
                session_id: session_id(),
                role: lanting_types::Role::User,
                parts: vec![Part::Text {
                    text: "original".to_owned(),
                }],
                run_id: None,
                created_at: timestamp(),
            },
            Message {
                id: assistant_message,
                session_id: session_id(),
                role: lanting_types::Role::Assistant,
                parts: vec![Part::Text {
                    text: "answer".to_owned(),
                }],
                run_id: None,
                created_at: timestamp(),
            },
        ]);
    let app = router(Role::Owner, backend);
    let branched = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/branches", session_id()),
            Some(TOKEN),
            Some(json!({
                "before_message_id": user_message,
                "input": {"type": "text", "text": "edited prompt"}
            })),
        ))
        .await
        .unwrap();
    assert_eq!(branched.status(), StatusCode::CREATED);
    let branch = body_json(branched).await;
    assert_ne!(branch["session"]["id"], json!(session_id().to_string()));
    assert_eq!(branch["run"]["status"], json!("queued"));

    let rated = app
        .clone()
        .oneshot(request(
            "PUT",
            &format!("/messages/{assistant_message}/feedback"),
            Some(TOKEN),
            Some(json!({"rating": "up", "reason": "useful"})),
        ))
        .await
        .unwrap();
    assert_eq!(rated.status(), StatusCode::OK);
    assert_eq!(body_json(rated).await["rating"], json!("up"));

    let listed = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/sessions/{}/feedback", session_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(body_json(listed).await.as_array().unwrap().len(), 1);

    let cleared = app
        .oneshot(request(
            "PUT",
            &format!("/messages/{assistant_message}/feedback"),
            Some(TOKEN),
            Some(json!({"rating": null})),
        ))
        .await
        .unwrap();
    assert_eq!(cleared.status(), StatusCode::OK);
    assert_eq!(body_json(cleared).await, Value::Null);
}

#[tokio::test]
async fn public_share_renders_escaped_read_only_html_and_can_be_revoked() {
    let backend = MockBackend::default()
        .with_session(session_id())
        .with_messages(vec![
            Message {
                id: MessageId::new(Uuid::from_u128(0x601)),
                session_id: session_id(),
                role: lanting_types::Role::User,
                parts: vec![Part::Text {
                    text: "<script>alert(1)</script>".to_owned(),
                }],
                run_id: None,
                created_at: timestamp(),
            },
            Message {
                id: MessageId::new(Uuid::from_u128(0x602)),
                session_id: session_id(),
                role: lanting_types::Role::Assistant,
                parts: vec![
                    Part::Reasoning {
                        text: "private reasoning".to_owned(),
                    },
                    Part::Text {
                        text: "public answer".to_owned(),
                    },
                ],
                run_id: None,
                created_at: timestamp(),
            },
        ]);
    let app = router(Role::Owner, backend);
    let created = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/shares", session_id()),
            Some(TOKEN),
            Some(json!({"expires_in_hours": 24})),
        ))
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let created = body_json(created).await;
    let path = created["path"].as_str().unwrap().to_owned();
    let share_id = created["share"]["id"].as_str().unwrap().to_owned();

    let page = app
        .clone()
        .oneshot(request("GET", &path, None, None))
        .await
        .unwrap();
    assert_eq!(page.status(), StatusCode::OK);
    let html = body_text(page).await;
    assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert!(html.contains("public answer"));
    assert!(html.contains("Continue this chat"));
    assert!(!html.contains("private reasoning"));
    assert!(!html.contains("<script>alert(1)</script>"));

    let json_response = app
        .clone()
        .oneshot(request("GET", &format!("{path}/json"), None, None))
        .await
        .unwrap();
    assert_eq!(json_response.status(), StatusCode::OK);
    let json_body = body_json(json_response).await;
    assert_eq!(json_body["messages"].as_array().unwrap().len(), 2);

    let forked = app
        .clone()
        .oneshot(request("POST", &format!("{path}/fork"), Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(forked.status(), StatusCode::CREATED);
    let forked = body_json(forked).await;
    let forked_id = forked["id"].as_str().unwrap();
    assert_ne!(forked_id, session_id().to_string());
    assert_eq!(forked["title"], json!("seeded"));
    let forked_messages = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/sessions/{forked_id}/messages?limit=200"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    let forked_messages = body_json(forked_messages).await;
    assert_eq!(forked_messages.as_array().unwrap().len(), 2);
    assert_eq!(
        forked_messages[0]["parts"][0]["text"],
        json!("<script>alert(1)</script>")
    );
    assert_eq!(
        forked_messages[1]["parts"][0]["text"],
        json!("public answer")
    );
    assert!(!forked_messages.to_string().contains("private reasoning"));

    let revoked = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/shares/{share_id}"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(revoked.status(), StatusCode::OK);

    let gone = app
        .clone()
        .oneshot(request("GET", &path, None, None))
        .await
        .unwrap();
    assert_eq!(gone.status(), StatusCode::NOT_FOUND);
    let gone = app
        .oneshot(request("POST", &format!("{path}/fork"), Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(gone.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn generated_media_is_served_by_bearer_token_without_auth() {
    let token = "ab".repeat(32);
    let token_hash = hex::encode(Sha256::digest(token.as_bytes()));
    let backend = MockBackend::default();
    backend.media.lock().unwrap().push((
        token_hash,
        GeneratedMediaContent {
            mime: "video/mp4".to_owned(),
            bytes: vec![0, 1, 2, 3, 4],
        },
    ));
    let app = router(Role::Owner, backend);

    let response = app
        .clone()
        .oneshot(request("GET", &format!("/media/{token}"), None, None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get(axum::http::header::CONTENT_TYPE)
            .unwrap(),
        "video/mp4"
    );
    assert_eq!(
        response
            .headers()
            .get(axum::http::header::X_CONTENT_TYPE_OPTIONS)
            .unwrap(),
        "nosniff"
    );
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    assert_eq!(bytes.as_ref(), &[0, 1, 2, 3, 4]);

    let missing = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/media/{}", "cd".repeat(32)),
            None,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);

    let malformed = app
        .oneshot(request("GET", "/media/short", None, None))
        .await
        .unwrap();
    assert_eq!(malformed.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn media_library_lists_space_items_and_requires_auth() {
    let backend = Arc::new(MockBackend::default());
    backend.media_items.lock().unwrap().push(MediaItemView {
        id: Uuid::from_u128(0x77),
        kind: "image".to_owned(),
        mime: "image/png".to_owned(),
        byte_size: 123,
        session_id: Some(session_id()),
        run_id: None,
        created_at: timestamp(),
        url: "/media/library-token".to_owned(),
    });
    let state = AppState::new(
        backend,
        auth_state(Role::Member),
        None,
        Arc::new(CancelRegistry::memory()),
    );
    let app = build_router(state);

    let unauthenticated = app
        .clone()
        .oneshot(request("GET", "/media", None, None))
        .await
        .unwrap();
    assert_eq!(unauthenticated.status(), StatusCode::UNAUTHORIZED);

    let response = app
        .oneshot(request(
            "GET",
            &format!("/media?session_id={}&limit=10", session_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let items = body_json(response).await;
    assert_eq!(items.as_array().unwrap().len(), 1);
    assert_eq!(items[0]["kind"], json!("image"));
    assert_eq!(items[0]["url"], json!("/media/library-token"));
}

#[tokio::test]
async fn prompt_library_crud_roundtrip() {
    let app = router(Role::Member, MockBackend::default());
    let created = app
        .clone()
        .oneshot(request(
            "POST",
            "/prompts",
            Some(TOKEN),
            Some(json!({"title": "Summarize", "body": "Summarize this in 3 bullets"})),
        ))
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let prompt = body_json(created).await;
    let prompt_id = prompt["id"].as_str().unwrap().to_owned();
    assert_eq!(prompt["title"], json!("Summarize"));

    let listed = app
        .clone()
        .oneshot(request("GET", "/prompts", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(listed.status(), StatusCode::OK);
    assert_eq!(body_json(listed).await.as_array().unwrap().len(), 1);

    let updated = app
        .clone()
        .oneshot(request(
            "PATCH",
            &format!("/prompts/{prompt_id}"),
            Some(TOKEN),
            Some(json!({"title": "Brief summary"})),
        ))
        .await
        .unwrap();
    assert_eq!(updated.status(), StatusCode::OK);
    assert_eq!(body_json(updated).await["title"], json!("Brief summary"));

    let deleted = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/prompts/{prompt_id}"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(deleted.status(), StatusCode::NO_CONTENT);

    let empty = app
        .clone()
        .oneshot(request("GET", "/prompts", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(body_json(empty).await.as_array().unwrap().len(), 0);

    let invalid = app
        .clone()
        .oneshot(request(
            "POST",
            "/prompts",
            Some(TOKEN),
            Some(json!({"title": " ", "body": "x"})),
        ))
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(invalid).await["code"],
        json!("invalid_prompt_title")
    );
}

#[tokio::test]
async fn project_collections_are_created_and_filtered() {
    let app = router(Role::Owner, MockBackend::default());
    let project_id = Uuid::from_u128(0xc1);
    let created = app
        .clone()
        .oneshot(request(
            "POST",
            "/collections",
            Some(TOKEN),
            Some(json!({"name": "Project Docs", "project_id": project_id})),
        ))
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let collection = body_json(created).await;
    assert_eq!(collection["project_id"], json!(project_id));
    assert_eq!(collection["name"], json!("Project Docs"));

    let filtered = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/collections?project_id={project_id}"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(filtered.status(), StatusCode::OK);
    let rows = body_json(filtered).await;
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["project_id"], json!(project_id));

    let other = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/collections?project_id={}", Uuid::from_u128(0xc2)),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(body_json(other).await.as_array().unwrap().len(), 0);

    let all = app
        .oneshot(request("GET", "/collections", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(body_json(all).await.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn locked_chats_require_pin_and_unlock_grant_across_session_endpoints() {
    let app = router(
        Role::Owner,
        MockBackend::default().with_session(session_id()),
    );

    let initial = app
        .clone()
        .oneshot(request("GET", "/me/locked-chat-pin", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(body_json(initial).await["configured"], false);

    let configured = app
        .clone()
        .oneshot(request(
            "PUT",
            "/me/locked-chat-pin",
            Some(TOKEN),
            Some(json!({"pin": "1234"})),
        ))
        .await
        .unwrap();
    assert_eq!(configured.status(), StatusCode::OK);
    assert_eq!(body_json(configured).await["configured"], true);

    let locked = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/lock", session_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(locked.status(), StatusCode::OK);

    let hidden = app
        .clone()
        .oneshot(request("GET", "/sessions", Some(TOKEN), None))
        .await
        .unwrap();
    assert!(body_json(hidden).await.as_array().unwrap().is_empty());

    let denied = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/sessions/{}/messages?limit=200", session_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::NOT_FOUND);

    let unlocked = app
        .clone()
        .oneshot(request(
            "POST",
            "/me/locked-chat/unlock",
            Some(TOKEN),
            Some(json!({"pin": "1234"})),
        ))
        .await
        .unwrap();
    assert_eq!(unlocked.status(), StatusCode::OK);
    let token = body_json(unlocked).await["token"]
        .as_str()
        .unwrap()
        .to_owned();

    let listed = app
        .clone()
        .oneshot(with_locked_chat_token(
            request("GET", "/sessions/locked", Some(TOKEN), None),
            &token,
        ))
        .await
        .unwrap();
    assert_eq!(body_json(listed).await.as_array().unwrap().len(), 1);

    let messages = app
        .clone()
        .oneshot(with_locked_chat_token(
            request(
                "GET",
                &format!("/sessions/{}/messages?limit=200", session_id()),
                Some(TOKEN),
                None,
            ),
            &token,
        ))
        .await
        .unwrap();
    assert_eq!(messages.status(), StatusCode::OK);

    let unlocked_session = app
        .clone()
        .oneshot(with_locked_chat_token(
            request(
                "POST",
                &format!("/sessions/{}/unlock", session_id()),
                Some(TOKEN),
                None,
            ),
            &token,
        ))
        .await
        .unwrap();
    assert_eq!(unlocked_session.status(), StatusCode::OK);

    let visible = app
        .clone()
        .oneshot(request("GET", "/sessions", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(body_json(visible).await.as_array().unwrap().len(), 1);

    let _ = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/lock", session_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    let removed = app
        .clone()
        .oneshot(request(
            "DELETE",
            "/me/locked-chat-pin",
            Some(TOKEN),
            Some(json!({"pin": "1234"})),
        ))
        .await
        .unwrap();
    assert_eq!(removed.status(), StatusCode::OK);
    let visible = app
        .oneshot(request("GET", "/sessions", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(body_json(visible).await.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn locked_chat_pin_throttles_repeated_failures() {
    let app = router(Role::Owner, MockBackend::default());
    let configured = app
        .clone()
        .oneshot(request(
            "PUT",
            "/me/locked-chat-pin",
            Some(TOKEN),
            Some(json!({"pin": "1234"})),
        ))
        .await
        .unwrap();
    assert_eq!(configured.status(), StatusCode::OK);

    for attempt in 1..=5 {
        let response = app
            .clone()
            .oneshot(request(
                "POST",
                "/me/locked-chat/unlock",
                Some(TOKEN),
                Some(json!({"pin": "0000"})),
            ))
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            if attempt == 5 {
                StatusCode::TOO_MANY_REQUESTS
            } else {
                StatusCode::BAD_REQUEST
            }
        );
    }
    let throttled = app
        .clone()
        .oneshot(request(
            "POST",
            "/me/locked-chat/unlock",
            Some(TOKEN),
            Some(json!({"pin": "1234"})),
        ))
        .await
        .unwrap();
    assert_eq!(throttled.status(), StatusCode::TOO_MANY_REQUESTS);
    let status = app
        .oneshot(request("GET", "/me/locked-chat-pin", Some(TOKEN), None))
        .await
        .unwrap();
    let status = body_json(status).await;
    assert_eq!(status["attempts_remaining"], json!(0));
    assert!(status["locked_until"].is_string());
}

#[tokio::test]
async fn session_family_returns_the_root_conversation() {
    let backend = MockBackend::default().with_session(session_id());
    let app = router(Role::Member, backend);
    let response = app
        .oneshot(request(
            "GET",
            &format!("/sessions/{}/family", session_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let rows = body_json(response).await;
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["id"], json!(session_id()));
    assert_eq!(rows[0]["parent_session_id"], Value::Null);
}

#[tokio::test]
async fn speech_synthesis_returns_token_scoped_audio_and_validates_input() {
    let app = router(Role::Member, MockBackend::default());
    let created = app
        .clone()
        .oneshot(request(
            "POST",
            "/audio/speech",
            Some(TOKEN),
            Some(json!({"input": "  hello from lanting  "})),
        ))
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::OK);
    let clip = body_json(created).await;
    assert_eq!(clip["url"], json!("/media/audio-token"));
    assert_eq!(clip["mime"], json!("audio/mpeg"));
    assert_eq!(clip["model"], json!("gpt-4o-mini-tts"));
    assert_eq!(clip["voice"], json!("alloy"));

    let custom = app
        .clone()
        .oneshot(request(
            "POST",
            "/audio/speech",
            Some(TOKEN),
            Some(json!({"input": "hi", "model": "tts-1", "voice": "nova", "format": "wav"})),
        ))
        .await
        .unwrap();
    assert_eq!(custom.status(), StatusCode::OK);
    let clip = body_json(custom).await;
    assert_eq!(clip["model"], json!("tts-1"));
    assert_eq!(clip["voice"], json!("nova"));

    let invalid = app
        .clone()
        .oneshot(request(
            "POST",
            "/audio/speech",
            Some(TOKEN),
            Some(json!({"input": "   "})),
        ))
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(invalid).await["code"],
        json!("invalid_speech_request")
    );

    let unauthenticated = app
        .oneshot(request(
            "POST",
            "/audio/speech",
            None,
            Some(json!({"input": "hello"})),
        ))
        .await
        .unwrap();
    assert_eq!(unauthenticated.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn artifact_versions_and_collaborative_merge_roundtrip() {
    let backend = MockBackend::default().with_session(session_id());
    let owner = UserId::new(Uuid::from_u128(0x0e));
    let created = backend
        .create_artifact(
            tenant_id(),
            space_id(),
            session_id(),
            owner,
            NewArtifactInput {
                title: "Doc".to_owned(),
                kind: "document".to_owned(),
                language: "markdown".to_owned(),
                content: "a b c".to_owned(),
                message_id: None,
            },
        )
        .await
        .unwrap();

    let first = backend
        .apply_artifact_edit(
            tenant_id(),
            space_id(),
            created.id,
            owner,
            ArtifactCollabEdit {
                base_version: 1,
                content: Some("a X b c".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(first.artifact.version, 2);

    let merged = backend
        .apply_artifact_edit(
            tenant_id(),
            space_id(),
            created.id,
            owner,
            ArtifactCollabEdit {
                base_version: 1,
                content: Some("a b c Y".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(merged.artifact.version, 3);
    assert_eq!(merged.artifact.content, "a X b c Y");
    assert_eq!(merged.overlapping, 0);

    let app = router(Role::Owner, backend);
    let versions = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/artifacts/{}/versions", created.id),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(versions.status(), StatusCode::OK);
    let rows = body_json(versions).await;
    let numbers: Vec<i64> = rows
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["version"].as_i64().unwrap())
        .collect();
    assert_eq!(numbers, vec![3, 2, 1]);

    let unauthenticated = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/artifacts/{}/collab", created.id),
            None,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(unauthenticated.status(), StatusCode::UNAUTHORIZED);

    let no_upgrade = app
        .oneshot(request(
            "GET",
            &format!("/artifacts/{}/collab", created.id),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert!(no_upgrade.status().is_client_error());
}

#[tokio::test]
async fn artifact_collab_websocket_syncs_edits_and_presence() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message as WsMessage;

    async fn next_json<S>(socket: &mut S) -> Value
    where
        S: futures_util::Stream<Item = Result<WsMessage, tokio_tungstenite::tungstenite::Error>>
            + Unpin,
    {
        loop {
            let message = tokio::time::timeout(Duration::from_secs(5), socket.next())
                .await
                .expect("frame timed out")
                .expect("socket closed")
                .expect("socket error");
            if let Ok(text) = message.to_text() {
                return serde_json::from_str(text).expect("json frame");
            }
        }
    }

    let artifact_id = Uuid::from_u128(0x9a);
    let backend = MockBackend::default().with_session(session_id());
    let seed = ArtifactView {
        id: artifact_id,
        session_id: session_id(),
        run_id: None,
        message_id: None,
        title: "Doc".to_owned(),
        kind: "document".to_owned(),
        language: "markdown".to_owned(),
        content: "a b c".to_owned(),
        version: 1,
        created_at: timestamp(),
        updated_at: timestamp(),
    };
    backend.artifacts.lock().unwrap().push(seed.clone());
    backend.record_artifact_version(&seed, None);
    let app = router(Role::Owner, backend);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let url = format!("ws://{addr}/artifacts/{artifact_id}/collab?token={TOKEN}");
    let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();

    let sync = loop {
        let frame = next_json(&mut socket).await;
        if frame["type"] == json!("sync") {
            break frame;
        }
    };
    assert_eq!(sync["artifact"]["version"], json!(1));
    assert_eq!(sync["can_write"], json!(true));
    assert_eq!(sync["participants"].as_array().unwrap().len(), 1);
    let client_id = sync["client_id"].as_str().unwrap().to_owned();

    socket
        .send(WsMessage::Text(
            json!({ "type": "hello", "name": "Alice" })
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let participants = loop {
        let frame = next_json(&mut socket).await;
        if frame["type"] == json!("participants")
            && frame["participants"]
                .as_array()
                .unwrap()
                .iter()
                .any(|participant| participant["name"] == json!("Alice"))
        {
            break frame;
        }
    };
    assert_eq!(participants["participants"][0]["can_write"], json!(true));

    socket
        .send(WsMessage::Text(
            json!({
                "type": "edit",
                "base_version": 1,
                "op_id": "op-1",
                "content": "a X b c",
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    let first = loop {
        let frame = next_json(&mut socket).await;
        if frame["type"] == json!("update") {
            break frame;
        }
    };
    assert_eq!(first["artifact"]["version"], json!(2));
    assert_eq!(first["artifact"]["content"], json!("a X b c"));
    assert_eq!(first["author_client_id"], json!(client_id));
    assert_eq!(first["op_id"], json!("op-1"));

    socket
        .send(WsMessage::Text(
            json!({
                "type": "presence",
                "cursor": { "line": 1, "column": 2 },
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    let presence = loop {
        let frame = next_json(&mut socket).await;
        if frame["type"] == json!("presence") {
            break frame;
        }
    };
    assert_eq!(presence["client_id"], json!(client_id));
    assert_eq!(presence["cursor"]["line"], json!(1));

    socket
        .send(WsMessage::Text(
            json!({
                "type": "edit",
                "base_version": 1,
                "op_id": "op-2",
                "content": "a b c Y",
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    let merged = loop {
        let frame = next_json(&mut socket).await;
        if frame["type"] == json!("update") && frame["op_id"] == json!("op-2") {
            break frame;
        }
    };
    assert_eq!(merged["artifact"]["version"], json!(3));
    assert_eq!(merged["artifact"]["content"], json!("a X b c Y"));
    assert_eq!(merged["overlapping"], json!(0));

    socket.close(None).await.unwrap();
    server.abort();
}

#[tokio::test]
async fn run_accepts_agent_and_reasoning_effort_options() {
    let backend = Arc::new(MockBackend::default().with_session(session_id()));
    let state = AppState::new(
        backend.clone(),
        auth_state(Role::Owner),
        None,
        Arc::new(CancelRegistry::memory()),
    );
    let app = build_router(state);
    let agent_id = Uuid::from_u128(0xa1);

    let created = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/runs", session_id()),
            Some(TOKEN),
            Some(json!({
                "input": {"type": "text", "text": "hello"},
                "agent_id": agent_id,
                "reasoning_effort": "high",
                "permission_mode": "approve_for_me",
                "mode": "search",
                "max_steps": 32,
                "workspace_root": "/home/member/code/lanting",
            })),
        ))
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let options = backend.last_run_options.lock().unwrap().clone().unwrap();
    assert_eq!(options.agent_id, Some(AgentId::new(agent_id)));
    assert_eq!(
        options.budget,
        Some(json!({
            "reasoning_effort": "high",
            "permission_mode": "approve_for_me",
            "mode": "search",
            "max_steps": 32,
            "workspace_root": "/home/member/code/lanting"
        }))
    );

    let unlimited = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/runs", session_id()),
            Some(TOKEN),
            Some(json!({
                "input": {"type": "text", "text": "keep going"},
                "max_steps": 0,
            })),
        ))
        .await
        .unwrap();
    assert_eq!(unlimited.status(), StatusCode::CREATED);
    let unlimited_options = backend.last_run_options.lock().unwrap().clone().unwrap();
    assert_eq!(unlimited_options.budget, Some(json!({"max_steps": 0})));

    let invalid = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/runs", session_id()),
            Some(TOKEN),
            Some(json!({
                "input": {"type": "text", "text": "hello"},
                "reasoning_effort": "extreme",
            })),
        ))
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(invalid).await["code"],
        json!("invalid_reasoning_effort")
    );

    let invalid_mode = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/runs", session_id()),
            Some(TOKEN),
            Some(json!({
                "input": {"type": "text", "text": "hello"},
                "mode": "unknown",
            })),
        ))
        .await
        .unwrap();
    assert_eq!(invalid_mode.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(invalid_mode).await["code"],
        json!("invalid_run_mode")
    );

    let invalid_permission = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/runs", session_id()),
            Some(TOKEN),
            Some(json!({
                "input": {"type": "text", "text": "hello"},
                "permission_mode": "unrestricted",
            })),
        ))
        .await
        .unwrap();
    assert_eq!(invalid_permission.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(invalid_permission).await["code"],
        json!("invalid_permission_mode")
    );

    let invalid_max_steps = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/runs", session_id()),
            Some(TOKEN),
            Some(json!({
                "input": {"type": "text", "text": "hello"},
                "max_steps": 1001,
            })),
        ))
        .await
        .unwrap();
    assert_eq!(invalid_max_steps.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(invalid_max_steps).await["code"],
        json!("invalid_max_steps")
    );

    let study = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/runs", session_id()),
            Some(TOKEN),
            Some(json!({
                "input": {"type": "text", "text": "teach me recursion"},
                "mode": "study",
            })),
        ))
        .await
        .unwrap();
    assert_eq!(study.status(), StatusCode::CREATED);
    let options = backend.last_run_options.lock().unwrap().clone().unwrap();
    assert_eq!(options.budget, Some(json!({"mode": "study"})));

    let code = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/runs", session_id()),
            Some(TOKEN),
            Some(json!({
                "input": {"type": "text", "text": "fix the failing test"},
                "mode": "code",
            })),
        ))
        .await
        .unwrap();
    assert_eq!(code.status(), StatusCode::CREATED);
    let options = backend.last_run_options.lock().unwrap().clone().unwrap();
    assert_eq!(options.budget, Some(json!({"mode": "code"})));

    let shopping = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/runs", session_id()),
            Some(TOKEN),
            Some(json!({
                "input": {"type": "text", "text": "find a quiet laptop under $1200"},
                "mode": "shopping",
            })),
        ))
        .await
        .unwrap();
    assert_eq!(shopping.status(), StatusCode::CREATED);
    let options = backend.last_run_options.lock().unwrap().clone().unwrap();
    assert_eq!(options.budget, Some(json!({"mode": "shopping"})));

    let plan = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/runs", session_id()),
            Some(TOKEN),
            Some(json!({
                "input": {"type": "text", "text": "make an implementation plan"},
                "mode": "plan",
            })),
        ))
        .await
        .unwrap();
    assert_eq!(plan.status(), StatusCode::CREATED);
    let options = backend.last_run_options.lock().unwrap().clone().unwrap();
    assert_eq!(options.budget, Some(json!({"mode": "plan"})));

    let goal_id = Uuid::from_u128(0xb1);
    let goal = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/runs", session_id()),
            Some(TOKEN),
            Some(json!({
                "input": {"type": "text", "text": "continue the goal"},
                "mode": "goal",
                "goal_id": goal_id,
            })),
        ))
        .await
        .unwrap();
    assert_eq!(goal.status(), StatusCode::CREATED);
    let options = backend.last_run_options.lock().unwrap().clone().unwrap();
    assert_eq!(
        options.budget,
        Some(json!({"mode": "goal", "goal_id": goal_id}))
    );

    let invalid_goal = app
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/runs", session_id()),
            Some(TOKEN),
            Some(json!({
                "input": {"type": "text", "text": "hello"},
                "mode": "search",
                "goal_id": goal_id,
            })),
        ))
        .await
        .unwrap();
    assert_eq!(invalid_goal.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(invalid_goal).await["code"],
        json!("goal_id_requires_goal_mode")
    );
}

#[tokio::test]
async fn run_budget_includes_deduplicated_knowledge_collection_scope() {
    let backend = Arc::new(MockBackend::default());
    let state = AppState::new(
        backend.clone(),
        auth_state(Role::Owner),
        None,
        Arc::new(CancelRegistry::memory()),
    );
    let app = build_router(state);

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/sessions",
            Some(TOKEN),
            Some(json!({"title": "Knowledge group", "group_chat": true})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let session = body_json(response).await;
    let session_id: SessionId = serde_json::from_value(session["id"].clone()).unwrap();
    let first = CollectionId::new(Uuid::from_u128(0x7001));
    let second = CollectionId::new(Uuid::from_u128(0x7002));

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{session_id}/runs"),
            Some(TOKEN),
            Some(json!({
                "input": {"type": "text", "text": "use scoped knowledge"},
                "knowledge_collection_ids": [first, second, first],
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let options = backend.last_run_options.lock().unwrap().clone().unwrap();
    assert_eq!(
        options.budget,
        Some(json!({"knowledge_collection_ids": [first, second]}))
    );

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{session_id}/runs"),
            Some(TOKEN),
            Some(json!({
                "input": {"type": "text", "text": "empty selection"},
                "knowledge_collection_ids": [],
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let options = backend.last_run_options.lock().unwrap().clone().unwrap();
    assert_eq!(options.budget, None);

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{session_id}/runs"),
            Some(TOKEN),
            Some(json!({
                "input": {"type": "text", "text": "omitted selection"},
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let options = backend.last_run_options.lock().unwrap().clone().unwrap();
    assert_eq!(options.budget, None);

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{session_id}/branches"),
            Some(TOKEN),
            Some(json!({
                "input": {"type": "text", "text": "branch with scope"},
                "knowledge_collection_ids": [second, first, second],
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let options = backend.last_run_options.lock().unwrap().clone().unwrap();
    assert_eq!(
        options.budget,
        Some(json!({"knowledge_collection_ids": [second, first]}))
    );

    let runs_before = backend.runs.lock().unwrap().len();
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{session_id}/messages"),
            Some(TOKEN),
            Some(json!({
                "input": {"type": "text", "text": "human only"},
                "knowledge_collection_ids": [first, second],
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let human = body_json(response).await;
    assert_eq!(human["run"], Value::Null);
    assert_eq!(backend.runs.lock().unwrap().len(), runs_before);

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{session_id}/messages"),
            Some(TOKEN),
            Some(json!({
                "input": {"type": "text", "text": "@ChatGPT use scoped knowledge"},
                "knowledge_collection_ids": [second, first, second],
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let assistant = body_json(response).await;
    assert!(assistant["run"]["id"].is_string());
    let options = backend.last_run_options.lock().unwrap().clone().unwrap();
    assert_eq!(
        options.budget,
        Some(json!({"knowledge_collection_ids": [second, first]}))
    );

    let too_many: Vec<CollectionId> = (0..21)
        .map(|index| CollectionId::new(Uuid::from_u128(0x7100 + index)))
        .collect();

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{session_id}/runs"),
            Some(TOKEN),
            Some(json!({
                "input": {"type": "text", "text": "too many"},
                "knowledge_collection_ids": too_many.clone(),
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("too_many_knowledge_collections")
    );

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{session_id}/branches"),
            Some(TOKEN),
            Some(json!({
                "input": {"type": "text", "text": "too many"},
                "knowledge_collection_ids": too_many.clone(),
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("too_many_knowledge_collections")
    );

    let response = app
        .oneshot(request(
            "POST",
            &format!("/sessions/{session_id}/messages"),
            Some(TOKEN),
            Some(json!({
                "input": {"type": "text", "text": "@ChatGPT too many"},
                "knowledge_collection_ids": too_many,
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("too_many_knowledge_collections")
    );
}

#[tokio::test]
async fn agent_templates_include_deep_research_with_its_own_budget() {
    let app = router(Role::Owner, MockBackend::default());
    let response = app
        .oneshot(request("GET", "/agent-templates", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let templates = body_json(response).await;
    let deep = templates
        .as_array()
        .unwrap()
        .iter()
        .find(|template| template["id"] == json!("deep-research"))
        .expect("deep-research template");
    let agent = &deep["agents"][0];
    assert_eq!(agent["name"], json!("Deep Researcher"));
    assert_eq!(agent["model"], json!("gpt-5"));
    assert!(
        agent["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool == "deep_research")
    );
    assert_eq!(agent["budget"]["max_steps"], json!(24));
    assert!(
        templates
            .as_array()
            .unwrap()
            .iter()
            .any(|template| template["id"] == json!("writing-editor"))
    );
    let browser = templates
        .as_array()
        .unwrap()
        .iter()
        .find(|template| template["id"] == json!("browser-agent"))
        .expect("browser-agent template");
    assert!(
        browser["agents"][0]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool == "browser")
    );
    let study = templates
        .as_array()
        .unwrap()
        .iter()
        .find(|template| template["id"] == json!("study-coach"))
        .expect("study-coach template");
    assert_eq!(study["agents"][0]["name"], json!("Study Coach"));
    assert!(
        study["agents"][0]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool == "artifact")
    );
    let coding = templates
        .as_array()
        .unwrap()
        .iter()
        .find(|template| template["id"] == json!("coding-agent"))
        .expect("coding-agent template");
    assert_eq!(coding["agents"][0]["name"], json!("Coding Agent"));
    assert!(
        coding["agents"][0]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool == "computer_exec")
    );
    let shopping = templates
        .as_array()
        .unwrap()
        .iter()
        .find(|template| template["id"] == json!("shopping-researcher"))
        .expect("shopping-researcher template");
    assert_eq!(shopping["agents"][0]["name"], json!("Shopping Researcher"));
    assert!(
        shopping["agents"][0]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool == "browser")
    );
}

#[tokio::test]
async fn scheduled_tasks_crud_and_run_now_roundtrip() {
    let app = router(Role::Owner, MockBackend::default());
    let created = app
        .clone()
        .oneshot(request(
            "POST",
            "/tasks",
            Some(TOKEN),
            Some(json!({
                "name": "Daily brief",
                "prompt": "Summarize the workspace",
                "interval_minutes": 60
            })),
        ))
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let created = body_json(created).await;
    let task_id = created["id"].as_str().unwrap().to_owned();
    assert_eq!(created["enabled"], json!(true));
    assert_eq!(created["interval_minutes"], json!(60));
    assert_eq!(created["schedule_kind"], "interval");
    assert_eq!(created["timezone"], "UTC");

    let listed = app
        .clone()
        .oneshot(request("GET", "/tasks", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(body_json(listed).await.as_array().unwrap().len(), 1);

    let updated = app
        .clone()
        .oneshot(request(
            "PATCH",
            &format!("/tasks/{task_id}"),
            Some(TOKEN),
            Some(json!({"enabled": false, "interval_minutes": 15})),
        ))
        .await
        .unwrap();
    assert_eq!(updated.status(), StatusCode::OK);
    let updated = body_json(updated).await;
    assert_eq!(updated["enabled"], json!(false));
    assert_eq!(updated["interval_minutes"], json!(15));

    let triggered = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/tasks/{task_id}/run-now"),
            Some(TOKEN),
            Some(json!({})),
        ))
        .await
        .unwrap();
    assert_eq!(triggered.status(), StatusCode::OK);

    let deleted = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/tasks/{task_id}"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(deleted.status(), StatusCode::NO_CONTENT);

    let empty = app
        .oneshot(request("GET", "/tasks", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(body_json(empty).await, json!([]));
}

#[tokio::test]
async fn scheduled_tasks_support_timezone_aware_calendar_schedules() {
    let app = router(Role::Owner, MockBackend::default());
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/tasks",
            Some(TOKEN),
            Some(json!({
                "name": "Weekly review",
                "prompt": "Review metrics",
                "schedule_kind": "weekly",
                "timezone": "Asia/Shanghai",
                "run_time": "09:30",
                "weekdays": [1, 3, 5]
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let task = body_json(response).await;
    assert_eq!(task["schedule_kind"], "weekly");
    assert_eq!(task["timezone"], "Asia/Shanghai");
    assert_eq!(task["run_time"], "09:30");
    assert_eq!(task["weekdays"], json!([1, 3, 5]));
    assert!(task["next_run_at"].is_string());

    let invalid_timezone = app
        .clone()
        .oneshot(request(
            "POST",
            "/tasks",
            Some(TOKEN),
            Some(json!({
                "name": "Bad timezone",
                "prompt": "Test",
                "schedule_kind": "daily",
                "timezone": "Mars/Olympus",
                "run_time": "09:00"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(invalid_timezone.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(invalid_timezone).await["code"],
        "invalid_task_timezone"
    );

    let invalid_weekdays = app
        .oneshot(request(
            "POST",
            "/tasks",
            Some(TOKEN),
            Some(json!({
                "name": "Bad weekdays",
                "prompt": "Test",
                "schedule_kind": "weekly",
                "timezone": "UTC",
                "run_time": "09:00",
                "weekdays": []
            })),
        ))
        .await
        .unwrap();
    assert_eq!(invalid_weekdays.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(invalid_weekdays).await["code"],
        "invalid_task_schedule"
    );
}

#[tokio::test]
async fn webhook_tasks_create_rotate_trigger_and_revoke() {
    let backend = MockBackend::default().with_session(session_id());
    let app = router(Role::Owner, backend);
    let created = app
        .clone()
        .oneshot(request(
            "POST",
            "/tasks",
            Some(TOKEN),
            Some(json!({
                "name": "Deploy watcher",
                "prompt": "Summarize the deployment event",
                "schedule_kind": "webhook",
                "session_id": session_id()
            })),
        ))
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let task = body_json(created).await;
    assert_eq!(task["schedule_kind"], json!("webhook"));
    assert!(task["next_run_at"].is_null());
    assert_eq!(task["webhook_configured"], json!(false));
    let task_id = task["id"].as_str().unwrap().to_owned();

    let webhook = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/tasks/{task_id}/webhook"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(webhook.status(), StatusCode::CREATED);
    let webhook = body_json(webhook).await;
    let token = webhook["token"].as_str().unwrap().to_owned();
    assert_eq!(token.len(), 64);
    assert_eq!(webhook["webhook"]["configured"], json!(true));
    assert_eq!(webhook["path"], json!(format!("/task-webhooks/{token}")));

    let listed = app
        .clone()
        .oneshot(request("GET", "/tasks", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(
        body_json(listed).await[0]["webhook_configured"],
        json!(true)
    );

    let triggered = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/task-webhooks/{token}"),
            None,
            Some(json!({"event": "build.failed", "build": 42})),
        ))
        .await
        .unwrap();
    assert_eq!(triggered.status(), StatusCode::ACCEPTED);
    assert_eq!(body_json(triggered).await["accepted"], json!(true));

    let activity = app
        .clone()
        .oneshot(request("GET", "/activity?limit=5", Some(TOKEN), None))
        .await
        .unwrap();
    let activity = body_json(activity).await;
    assert_eq!(activity["working"].as_array().unwrap().len(), 1);
    assert_eq!(
        activity["working"][0]["link"],
        json!(format!("session:{}", session_id()))
    );

    let notifications = app
        .clone()
        .oneshot(request("GET", "/notifications?limit=20", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(
        body_json(notifications).await[0]["title"],
        json!("Webhook 任务已运行")
    );

    let rotated = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/tasks/{task_id}/webhook"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    let rotated = body_json(rotated).await;
    let new_token = rotated["token"].as_str().unwrap().to_owned();
    assert_ne!(new_token, token);

    let old = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/task-webhooks/{token}"),
            None,
            Some(json!({})),
        ))
        .await
        .unwrap();
    assert_eq!(old.status(), StatusCode::NOT_FOUND);

    let invalid = app
        .clone()
        .oneshot(raw_request(
            "POST",
            &format!("/task-webhooks/{new_token}"),
            None,
            "application/json",
            "{not-json",
        ))
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(invalid).await["code"],
        json!("invalid_webhook_payload")
    );

    let empty = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/task-webhooks/{new_token}"),
            None,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(empty.status(), StatusCode::ACCEPTED);

    let revoked = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/tasks/{task_id}/webhook"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(revoked.status(), StatusCode::OK);
    assert_eq!(body_json(revoked).await["configured"], json!(false));

    let after_revoke = app
        .oneshot(request(
            "POST",
            &format!("/task-webhooks/{new_token}"),
            None,
            Some(json!({})),
        ))
        .await
        .unwrap();
    assert_eq!(after_revoke.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn connectors_bind_agents_rotate_webhooks_and_stay_out_of_tasks() {
    let app = router(Role::Owner, MockBackend::default());
    let agent = app
        .clone()
        .oneshot(request(
            "POST",
            "/agents",
            Some(TOKEN),
            Some(json!({
                "name": "Issue triage",
                "description": "Triage incoming issues",
                "model": "openai:gpt-4o",
                "system_prompt": "Summarize each issue and suggest an owner."
            })),
        ))
        .await
        .unwrap();
    assert_eq!(agent.status(), StatusCode::CREATED);
    let agent_id = body_json(agent).await["id"].as_str().unwrap().to_owned();

    let created = app
        .clone()
        .oneshot(request(
            "POST",
            "/connectors",
            Some(TOKEN),
            Some(json!({
                "name": "GitHub issue",
                "prompt": "Triage this payload: {{payload}}",
                "agent_id": agent_id
            })),
        ))
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let created = body_json(created).await;
    assert_eq!(created["connector"]["source_kind"], json!("connector"));
    assert_eq!(created["connector"]["agent_id"], json!(agent_id));
    assert_eq!(created["connector"]["schedule_kind"], json!("webhook"));
    let connector_id = created["connector"]["id"].as_str().unwrap().to_owned();
    let token = created["webhook"]["token"].as_str().unwrap().to_owned();
    assert_eq!(
        created["webhook"]["path"],
        json!(format!("/connector-webhooks/{token}"))
    );

    let tasks = app
        .clone()
        .oneshot(request("GET", "/tasks", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(body_json(tasks).await, json!([]));
    let connectors = app
        .clone()
        .oneshot(request("GET", "/connectors", Some(TOKEN), None))
        .await
        .unwrap();
    let connectors = body_json(connectors).await;
    assert_eq!(connectors.as_array().unwrap().len(), 1);
    assert_eq!(connectors[0]["id"], json!(connector_id));

    let triggered = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/connector-webhooks/{token}"),
            None,
            Some(json!({"issue": 42, "title": "Broken build"})),
        ))
        .await
        .unwrap();
    assert_eq!(triggered.status(), StatusCode::ACCEPTED);

    let updated = app
        .clone()
        .oneshot(request(
            "PATCH",
            &format!("/connectors/{connector_id}"),
            Some(TOKEN),
            Some(json!({"agent_id": null, "model": ""})),
        ))
        .await
        .unwrap();
    assert_eq!(updated.status(), StatusCode::OK);
    let updated = body_json(updated).await;
    assert!(updated["agent_id"].is_null());
    assert!(updated["model"].is_null());

    let rotated = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/connectors/{connector_id}/rotate-token"),
            Some(TOKEN),
            Some(json!({})),
        ))
        .await
        .unwrap();
    assert_eq!(rotated.status(), StatusCode::CREATED);
    let new_token = body_json(rotated).await["token"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(new_token, token);

    let old = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/connector-webhooks/{token}"),
            None,
            Some(json!({})),
        ))
        .await
        .unwrap();
    assert_eq!(old.status(), StatusCode::NOT_FOUND);

    let invalid_agent = app
        .clone()
        .oneshot(request(
            "PATCH",
            &format!("/connectors/{connector_id}"),
            Some(TOKEN),
            Some(json!({"agent_id": Uuid::from_u128(0xdead).to_string()})),
        ))
        .await
        .unwrap();
    assert_eq!(invalid_agent.status(), StatusCode::NOT_FOUND);

    let disabled = app
        .clone()
        .oneshot(request(
            "PATCH",
            &format!("/connectors/{connector_id}"),
            Some(TOKEN),
            Some(json!({"enabled": false})),
        ))
        .await
        .unwrap();
    assert_eq!(disabled.status(), StatusCode::OK);
    let rejected = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/connectors/{connector_id}/trigger"),
            Some(TOKEN),
            Some(json!({})),
        ))
        .await
        .unwrap();
    assert_eq!(rejected.status(), StatusCode::CONFLICT);
    assert_eq!(
        body_json(rejected).await["code"],
        json!("connector_disabled")
    );
    let enabled = app
        .clone()
        .oneshot(request(
            "PATCH",
            &format!("/connectors/{connector_id}"),
            Some(TOKEN),
            Some(json!({"enabled": true})),
        ))
        .await
        .unwrap();
    assert_eq!(enabled.status(), StatusCode::OK);

    let manual = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/connectors/{connector_id}/trigger"),
            Some(TOKEN),
            Some(json!({})),
        ))
        .await
        .unwrap();
    assert_eq!(manual.status(), StatusCode::OK);
    assert!(body_json(manual).await["next_run_at"].is_string());

    let deleted = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/connectors/{connector_id}"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(deleted.status(), StatusCode::NO_CONTENT);
    let empty = app
        .oneshot(request("GET", "/connectors", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(body_json(empty).await, json!([]));
}

#[tokio::test]
async fn task_shares_publish_import_and_revoke_a_task_template() {
    let app = router(Role::Owner, MockBackend::default());
    let created = app
        .clone()
        .oneshot(request(
            "POST",
            "/tasks",
            Some(TOKEN),
            Some(json!({
                "name": "Daily brief",
                "prompt": "Summarize the workspace",
                "interval_minutes": 60
            })),
        ))
        .await
        .unwrap();
    let task = body_json(created).await;
    let task_id = task["id"].as_str().unwrap().to_owned();

    let shared = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/tasks/{task_id}/shares"),
            Some(TOKEN),
            Some(json!({})),
        ))
        .await
        .unwrap();
    assert_eq!(shared.status(), StatusCode::CREATED);
    let shared = body_json(shared).await;
    let share_id = shared["share"]["id"].as_str().unwrap().to_owned();
    let token = shared["token"].as_str().unwrap().to_owned();
    assert_eq!(shared["path"], json!(format!("/task-shares/{token}")));

    let listed = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/tasks/{task_id}/shares"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(body_json(listed).await.as_array().unwrap().len(), 1);

    let html = app
        .clone()
        .oneshot(request("GET", &format!("/task-shares/{token}"), None, None))
        .await
        .unwrap();
    assert_eq!(html.status(), StatusCode::OK);
    let html = body_text(html).await;
    assert!(html.contains("Daily brief"));
    assert!(html.contains("Summarize the workspace"));
    assert!(html.contains(&token));

    let public_json = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/task-shares/{token}/json"),
            None,
            None,
        ))
        .await
        .unwrap();
    let profile = body_json(public_json).await;
    assert_eq!(profile["name"], json!("Daily brief"));
    assert_eq!(profile["schedule_kind"], json!("interval"));
    assert_eq!(profile["interval_minutes"], json!(60));
    assert!(profile.get("user_id").is_none());

    let imported = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/task-shares/{token}/import"),
            Some(TOKEN),
            Some(json!({})),
        ))
        .await
        .unwrap();
    assert_eq!(imported.status(), StatusCode::CREATED);
    let imported = body_json(imported).await;
    assert_ne!(imported["id"], json!(task_id));
    assert_eq!(imported["name"], json!("Daily brief"));
    assert_eq!(imported["schedule_kind"], json!("interval"));
    assert_eq!(imported["interval_minutes"], json!(60));
    assert!(imported["next_run_at"].is_string());

    let tasks = app
        .clone()
        .oneshot(request("GET", "/tasks", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(body_json(tasks).await.as_array().unwrap().len(), 2);

    let revoked = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/task-shares/{share_id}"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(revoked.status(), StatusCode::OK);
    assert!(body_json(revoked).await["revoked_at"].is_string());

    let after_revoke = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/task-shares/{token}/json"),
            None,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(after_revoke.status(), StatusCode::NOT_FOUND);

    let import_after_revoke = app
        .oneshot(request(
            "POST",
            &format!("/task-shares/{token}/import"),
            Some(TOKEN),
            Some(json!({})),
        ))
        .await
        .unwrap();
    assert_eq!(import_after_revoke.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn pulse_generate_list_and_read_roundtrip() {
    let app = router(Role::Owner, MockBackend::default());
    let generated = app
        .clone()
        .oneshot(request("POST", "/pulse/generate", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(generated.status(), StatusCode::OK);
    let digest = body_json(generated).await;
    let id = digest["id"].as_str().unwrap().to_owned();
    assert!(digest["title"].as_str().unwrap().starts_with("Pulse"));
    assert_eq!(digest["items"].as_array().unwrap().len(), 2);
    assert!(digest["read_at"].is_null());

    let listed = app
        .clone()
        .oneshot(request("GET", "/pulse?limit=5", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(body_json(listed).await.as_array().unwrap().len(), 1);

    let read = app
        .oneshot(request(
            "POST",
            &format!("/pulse/{id}/read"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(read.status(), StatusCode::OK);
    assert!(body_json(read).await["read_at"].is_string());
}

#[tokio::test]
async fn notifications_list_mark_one_and_mark_all_read() {
    let backend = MockBackend::default();
    let first = Uuid::from_u128(0x901);
    let second = Uuid::from_u128(0x902);
    for (id, title) in [(first, "群聊新消息"), (second, "定时任务已运行")] {
        backend
            .notifications
            .lock()
            .unwrap()
            .push(NotificationView {
                id,
                kind: "test".to_owned(),
                title: title.to_owned(),
                body: "detail".to_owned(),
                link: Some(format!("session:{}", session_id())),
                read_at: None,
                created_at: timestamp(),
            });
    }
    let app = router(Role::Owner, backend);
    let response = app
        .clone()
        .oneshot(request("GET", "/notifications?limit=20", Some(TOKEN), None))
        .await
        .unwrap();
    let listed = body_json(response).await;
    assert_eq!(listed.as_array().unwrap().len(), 2);

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/notifications/{first}/read"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert!(body_json(response).await["read_at"].is_string());

    let response = app
        .oneshot(request(
            "POST",
            "/notifications/read-all",
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(body_json(response).await["updated"], json!(1));
}

#[tokio::test]
async fn activity_groups_runs_tasks_and_notifications() {
    let backend = MockBackend::default().with_session(session_id());
    let active_run = RunId::new(Uuid::from_u128(0x911));
    let finished_run = RunId::new(Uuid::from_u128(0x912));
    {
        let mut runs = backend.runs.lock().unwrap();
        runs.push(RunView {
            id: active_run,
            session_id: session_id(),
            status: RunStatus::Streaming,
            created_at: timestamp(),
        });
        runs.push(RunView {
            id: finished_run,
            session_id: session_id(),
            status: RunStatus::Completed,
            created_at: timestamp(),
        });
    }
    let task_id = Uuid::from_u128(0x913);
    backend.tasks.lock().unwrap().push(ScheduledTaskView {
        id: task_id,
        name: "Daily brief".to_owned(),
        prompt: "Summarize updates".to_owned(),
        model: None,
        project_id: None,
        session_id: Some(session_id()),
        agent_id: None,
        interval_minutes: Some(60),
        schedule_kind: "interval".to_owned(),
        source_kind: "task".to_owned(),
        timezone: "UTC".to_owned(),
        run_time: None,
        weekdays: Vec::new(),
        day_of_month: None,
        run_at: None,
        enabled: true,
        last_run_at: None,
        next_run_at: Some(timestamp()),
        last_run_id: None,
        webhook_configured: false,
        webhook_last_triggered_at: None,
        created_at: timestamp(),
        updated_at: timestamp(),
    });
    let notification_id = Uuid::from_u128(0x914);
    backend
        .notifications
        .lock()
        .unwrap()
        .push(NotificationView {
            id: notification_id,
            kind: "task".to_owned(),
            title: "任务已运行".to_owned(),
            body: "Daily brief 已完成".to_owned(),
            link: Some(format!("session:{}", session_id())),
            read_at: None,
            created_at: timestamp(),
        });

    let app = router(Role::Owner, backend);
    let response = app
        .oneshot(request("GET", "/activity?limit=5", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let activity = body_json(response).await;
    assert_eq!(activity["working"].as_array().unwrap().len(), 1);
    assert_eq!(activity["working"][0]["run_id"], json!(active_run));
    assert_eq!(activity["working"][0]["status"], json!("streaming"));
    assert_eq!(
        activity["working"][0]["link"],
        json!(format!("session:{}", session_id()))
    );
    assert_eq!(activity["done"].as_array().unwrap().len(), 1);
    assert_eq!(activity["done"][0]["run_id"], json!(finished_run));
    assert_eq!(activity["done"][0]["status"], json!("completed"));
    assert_eq!(activity["watching"].as_array().unwrap().len(), 1);
    assert_eq!(activity["watching"][0]["task_id"], json!(task_id));
    assert_eq!(activity["reminders"].as_array().unwrap().len(), 1);
    assert_eq!(
        activity["reminders"][0]["id"],
        json!(notification_id.to_string())
    );
    assert_eq!(activity["reminders"][0]["status"], json!("unread"));
}

#[tokio::test]
async fn sites_publish_update_remix_and_unpublish_an_artifact() {
    let app = router(
        Role::Owner,
        MockBackend::default().with_session(session_id()),
    );
    let created = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/artifacts", session_id()),
            Some(TOKEN),
            Some(json!({
                "title": "Landing",
                "kind": "code",
                "language": "html",
                "content": "<h1>Hello</h1>"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let artifact = body_json(created).await;
    let artifact_id = artifact["id"].as_str().unwrap().to_owned();

    let empty = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/artifacts/{artifact_id}/site"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert!(body_json(empty).await.is_null());

    let published = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/artifacts/{artifact_id}/site"),
            Some(TOKEN),
            Some(json!({"title": "My site", "description": "Landing page"})),
        ))
        .await
        .unwrap();
    assert_eq!(published.status(), StatusCode::OK);
    let published = body_json(published).await;
    let slug = published["slug"].as_str().unwrap().to_owned();
    assert_eq!(published["title"], json!("My site"));
    assert_eq!(published["description"], json!("Landing page"));
    assert_eq!(published["artifact_version"], json!(1));
    assert_eq!(published["path"], json!(format!("/sites/{slug}")));

    let listed = app
        .clone()
        .oneshot(request("GET", "/sites", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(body_json(listed).await.as_array().unwrap().len(), 1);

    let html = app
        .clone()
        .oneshot(request("GET", &format!("/sites/{slug}"), None, None))
        .await
        .unwrap();
    assert_eq!(html.status(), StatusCode::OK);
    assert!(body_text(html).await.contains("<h1>Hello</h1>"));

    let public_json = app
        .clone()
        .oneshot(request("GET", &format!("/sites/{slug}/json"), None, None))
        .await
        .unwrap();
    let public_json = body_json(public_json).await;
    assert_eq!(public_json["title"], json!("My site"));
    assert_eq!(public_json["content"], json!("<h1>Hello</h1>"));

    let updated = app
        .clone()
        .oneshot(request(
            "PATCH",
            &format!("/artifacts/{artifact_id}"),
            Some(TOKEN),
            Some(json!({"content": "<h1>Updated</h1>"})),
        ))
        .await
        .unwrap();
    assert_eq!(body_json(updated).await["version"], json!(2));

    let republished = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/artifacts/{artifact_id}/site"),
            Some(TOKEN),
            Some(json!({})),
        ))
        .await
        .unwrap();
    let republished = body_json(republished).await;
    assert_eq!(republished["slug"], json!(slug));
    assert_eq!(republished["title"], json!("My site"));
    assert_eq!(republished["description"], json!("Landing page"));
    assert_eq!(republished["artifact_version"], json!(2));

    let updated_html = app
        .clone()
        .oneshot(request("GET", &format!("/sites/{slug}"), None, None))
        .await
        .unwrap();
    assert!(body_text(updated_html).await.contains("<h1>Updated</h1>"));

    let remixed = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sites/{slug}/remix"),
            Some(TOKEN),
            Some(json!({})),
        ))
        .await
        .unwrap();
    assert_eq!(remixed.status(), StatusCode::CREATED);
    let remixed = body_json(remixed).await;
    assert_ne!(remixed["artifact"]["id"], json!(artifact_id));
    assert_eq!(remixed["artifact"]["content"], json!("<h1>Updated</h1>"));

    let unpublished = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/artifacts/{artifact_id}/site"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(unpublished.status(), StatusCode::NO_CONTENT);
    let gone = app
        .clone()
        .oneshot(request("GET", &format!("/sites/{slug}"), None, None))
        .await
        .unwrap();
    assert_eq!(gone.status(), StatusCode::NOT_FOUND);
    let site = app
        .oneshot(request(
            "GET",
            &format!("/artifacts/{artifact_id}/site"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert!(body_json(site).await.is_null());
}

#[tokio::test]
async fn public_profiles_showcase_owned_sites_without_private_account_data() {
    let app = router(
        Role::Owner,
        MockBackend::default().with_session(session_id()),
    );
    let updated_me = app
        .clone()
        .oneshot(request(
            "PATCH",
            "/me",
            Some(TOKEN),
            Some(json!({"display_name": "Ada"})),
        ))
        .await
        .unwrap();
    assert_eq!(body_json(updated_me).await["display_name"], json!("Ada"));

    let created = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/artifacts", session_id()),
            Some(TOKEN),
            Some(json!({
                "title": "Portfolio",
                "kind": "code",
                "language": "html",
                "content": "<h1>Portfolio</h1>"
            })),
        ))
        .await
        .unwrap();
    let artifact_id = body_json(created).await["id"].as_str().unwrap().to_owned();
    let published = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/artifacts/{artifact_id}/site"),
            Some(TOKEN),
            Some(json!({"title": "Ada portfolio", "description": "Selected work"})),
        ))
        .await
        .unwrap();
    let site = body_json(published).await;
    let site_id = site["id"].as_str().unwrap().to_owned();
    let site_slug = site["slug"].as_str().unwrap().to_owned();

    let initial = app
        .clone()
        .oneshot(request("GET", "/me/public-profile", Some(TOKEN), None))
        .await
        .unwrap();
    let initial = body_json(initial).await;
    assert!(initial["slug"].is_null());
    assert_eq!(initial["available_sites"][0]["id"], json!(site_id));

    let invalid = app
        .clone()
        .oneshot(request(
            "PUT",
            "/me/public-profile",
            Some(TOKEN),
            Some(json!({"slug": "api", "bio": "", "is_public": true})),
        ))
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(invalid).await["code"],
        json!("invalid_public_profile_slug")
    );

    let saved = app
        .clone()
        .oneshot(request(
            "PUT",
            "/me/public-profile",
            Some(TOKEN),
            Some(json!({
                "slug": "Ada-Labs",
                "bio": "Builds useful tools <daily>.",
                "is_public": true
            })),
        ))
        .await
        .unwrap();
    assert_eq!(saved.status(), StatusCode::OK);
    let saved = body_json(saved).await;
    assert_eq!(saved["slug"], json!("ada-labs"));
    assert_eq!(saved["path"], json!("/profiles/ada-labs"));
    assert_eq!(saved["display_name"], json!("Ada"));

    let selected = app
        .clone()
        .oneshot(request(
            "PUT",
            &format!("/me/public-profile/sites/{site_id}"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(selected.status(), StatusCode::OK);
    assert_eq!(
        body_json(selected).await["sites"][0]["slug"],
        json!(site_slug)
    );
    let exported = app
        .clone()
        .oneshot(request("GET", "/me/export", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(
        body_json(exported).await["public_profile"]["slug"],
        json!("ada-labs")
    );

    let html = app
        .clone()
        .oneshot(request("GET", "/profiles/ada-labs", None, None))
        .await
        .unwrap();
    assert_eq!(html.status(), StatusCode::OK);
    let html = body_text(html).await;
    assert!(html.contains("Ada portfolio"));
    assert!(html.contains("Builds useful tools &lt;daily&gt;."));
    assert!(!html.contains("mailto:"));

    let public_json = app
        .clone()
        .oneshot(request("GET", "/profiles/ada-labs/json", None, None))
        .await
        .unwrap();
    let public_json = body_json(public_json).await;
    assert_eq!(public_json["display_name"], json!("Ada"));
    assert_eq!(public_json["sites"][0]["title"], json!("Ada portfolio"));
    assert!(public_json.get("email").is_none());
    assert!(public_json.get("user_id").is_none());

    let removed = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/me/public-profile/sites/{site_id}"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(
        body_json(removed).await["sites"].as_array().unwrap().len(),
        0
    );

    let hidden = app
        .clone()
        .oneshot(request(
            "PUT",
            "/me/public-profile",
            Some(TOKEN),
            Some(json!({"slug": "ada-labs", "bio": "Private", "is_public": false})),
        ))
        .await
        .unwrap();
    assert_eq!(hidden.status(), StatusCode::OK);
    let gone = app
        .oneshot(request("GET", "/profiles/ada-labs", None, None))
        .await
        .unwrap();
    assert_eq!(gone.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn artifacts_can_be_saved_versioned_and_deleted() {
    let backend = MockBackend::default().with_session(session_id());
    let app = router(Role::Owner, backend);
    let created = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/artifacts", session_id()),
            Some(TOKEN),
            Some(json!({
                "title": "Release plan",
                "kind": "document",
                "language": "markdown",
                "content": "# Draft"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let created = body_json(created).await;
    let artifact_id = created["id"].as_str().unwrap().to_owned();
    assert_eq!(created["version"], json!(1));

    let updated = app
        .clone()
        .oneshot(request(
            "PATCH",
            &format!("/artifacts/{artifact_id}"),
            Some(TOKEN),
            Some(json!({"content": "# Revised"})),
        ))
        .await
        .unwrap();
    assert_eq!(updated.status(), StatusCode::OK);
    let updated = body_json(updated).await;
    assert_eq!(updated["version"], json!(2));
    assert_eq!(updated["content"], json!("# Revised"));

    let restored = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/artifacts/{artifact_id}/versions/1/restore"),
            Some(TOKEN),
            Some(json!({})),
        ))
        .await
        .unwrap();
    assert_eq!(restored.status(), StatusCode::OK);
    let restored = body_json(restored).await;
    assert_eq!(restored["version"], json!(3));
    assert_eq!(restored["content"], json!("# Draft"));

    let versions = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/artifacts/{artifact_id}/versions"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(versions.status(), StatusCode::OK);
    let numbers: Vec<i64> = body_json(versions)
        .await
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["version"].as_i64().unwrap())
        .collect();
    assert_eq!(numbers, vec![3, 2, 1]);

    let listed = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/sessions/{}/artifacts", session_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(body_json(listed).await.as_array().unwrap().len(), 1);

    let deleted = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/artifacts/{artifact_id}"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(deleted.status(), StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn space_artifact_list_returns_pages_and_honours_limit() {
    let app = router(
        Role::Owner,
        MockBackend::default().with_session(session_id()),
    );
    for title in ["First page", "Second page"] {
        let response = app
            .clone()
            .oneshot(request(
                "POST",
                &format!("/sessions/{}/artifacts", session_id()),
                Some(TOKEN),
                Some(json!({
                    "title": title,
                    "kind": "document",
                    "language": "markdown",
                    "content": "body"
                })),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
    }

    let response = app
        .clone()
        .oneshot(request("GET", "/artifacts", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await.as_array().unwrap().len(), 2);

    let response = app
        .oneshot(request("GET", "/artifacts?limit=1", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let limited = body_json(response).await;
    assert_eq!(limited.as_array().unwrap().len(), 1);
    assert_eq!(limited[0]["title"], json!("First page"));
}

#[tokio::test]
async fn presentation_artifacts_store_slides_and_export_as_json() {
    let app = router(
        Role::Owner,
        MockBackend::default().with_session(session_id()),
    );
    let content = json!({
        "slides": [
            {"title": "Intro", "body": "Hello"},
            {"title": "Details", "body": "World"}
        ]
    })
    .to_string();
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/artifacts", session_id()),
            Some(TOKEN),
            Some(json!({
                "title": "Deck",
                "kind": "presentation",
                "language": "slides",
                "content": content
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let artifact = body_json(response).await;
    assert_eq!(artifact["kind"], json!("presentation"));
    let artifact_id = artifact["id"].as_str().unwrap().to_owned();

    let response = app
        .oneshot(request(
            "POST",
            &format!("/artifacts/{artifact_id}/exports"),
            Some(TOKEN),
            Some(json!({"format": "original"})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let ticket = body_json(response).await;
    assert_eq!(ticket["filename"], json!("Deck.json"));
    assert_eq!(ticket["mime"], json!("application/json; charset=utf-8"));
}

#[tokio::test]
async fn artifact_comments_roundtrip_and_mention_triggers_a_run() {
    let app = router(
        Role::Owner,
        MockBackend::default().with_session(session_id()),
    );
    let created = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/artifacts", session_id()),
            Some(TOKEN),
            Some(json!({
                "title": "Release notes",
                "kind": "document",
                "language": "markdown",
                "content": "# Long draft"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let artifact_id = body_json(created).await["id"].as_str().unwrap().to_owned();

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/artifacts/{artifact_id}/comments"),
            Some(TOKEN),
            Some(json!({"body": "@ChatGPT make this shorter"})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let created = body_json(response).await;
    assert_eq!(
        created["comment"]["body"],
        json!("@ChatGPT make this shorter")
    );
    assert_eq!(created["comment"]["author_name"], json!("Member"));
    assert!(created["triggered_run_id"].is_string());
    let comment_id = created["comment"]["id"].as_str().unwrap().to_owned();

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/artifacts/{artifact_id}/comments"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await.as_array().unwrap().len(), 1);

    let response = app
        .clone()
        .oneshot(request(
            "PATCH",
            &format!("/artifacts/{artifact_id}/comments/{comment_id}"),
            Some(TOKEN),
            Some(json!({"resolved": true})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await["resolved"], json!(true));

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/artifacts/{artifact_id}/comments"),
            Some(TOKEN),
            Some(json!({"body": "  "})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("invalid_comment_body")
    );

    let response = app
        .oneshot(request(
            "DELETE",
            &format!("/artifacts/{artifact_id}/comments/{comment_id}"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn artifacts_can_be_exported_with_short_lived_download_tickets() {
    let app = router(
        Role::Owner,
        MockBackend::default().with_session(session_id()),
    );
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/artifacts", session_id()),
            Some(TOKEN),
            Some(json!({
                "title": "Release plan",
                "kind": "code",
                "language": "rust",
                "content": "fn main() {\n    println!(\"hello\");\n}\n"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let artifact = body_json(response).await;
    let artifact_id = artifact["id"].as_str().unwrap().to_owned();

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/artifacts/{artifact_id}/exports"),
            Some(TOKEN),
            Some(json!({ "format": "original", "expires_in_seconds": 120 })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let ticket = body_json(response).await;
    assert_eq!(ticket["artifact_id"], json!(artifact_id));
    assert_eq!(ticket["format"], json!("original"));
    assert_eq!(ticket["filename"], json!("Release plan.rs"));
    assert_eq!(ticket["mime"], json!("text/plain; charset=utf-8"));
    assert!(ticket["expires_at"].is_string());
    let path = ticket["path"].as_str().unwrap().to_owned();
    assert!(path.starts_with("/artifact-exports/"));

    let response = app
        .clone()
        .oneshot(request("GET", &path, None, None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get(axum::http::header::CONTENT_TYPE)
            .unwrap(),
        "text/plain; charset=utf-8"
    );
    let disposition = response
        .headers()
        .get(axum::http::header::CONTENT_DISPOSITION)
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    assert!(disposition.contains("filename=\"Release_plan.rs\""));
    assert!(disposition.contains("filename*=UTF-8''Release%20plan.rs"));
    assert_eq!(
        response
            .headers()
            .get(axum::http::header::CACHE_CONTROL)
            .unwrap(),
        "private, no-store"
    );
    assert_eq!(
        body_text(response).await,
        "fn main() {\n    println!(\"hello\");\n}\n"
    );

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/artifacts/{artifact_id}/exports"),
            Some(TOKEN),
            Some(json!({ "format": "json" })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let ticket = body_json(response).await;
    assert_eq!(ticket["filename"], json!("Release plan.json"));
    assert_eq!(ticket["mime"], json!("application/json; charset=utf-8"));
    let response = app
        .clone()
        .oneshot(request("GET", ticket["path"].as_str().unwrap(), None, None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let exported = body_json(response).await;
    assert_eq!(exported["id"], json!(artifact_id));
    assert_eq!(exported["title"], json!("Release plan"));
    assert_eq!(exported["content"], artifact["content"]);

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/artifacts/{artifact_id}/exports"),
            Some(TOKEN),
            Some(json!({ "format": "pdf" })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("invalid_artifact_export_format")
    );

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/artifacts/{artifact_id}/exports"),
            Some(TOKEN),
            Some(json!({ "expires_in_seconds": 1 })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("invalid_artifact_export_expiry")
    );

    let response = app
        .oneshot(request(
            "GET",
            &format!("/artifact-exports/{}", "0".repeat(64)),
            None,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn shared_artifacts_expose_safe_pages_and_import_as_copies() {
    let app = router(
        Role::Owner,
        MockBackend::default().with_session(session_id()),
    );
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{}/artifacts", session_id()),
            Some(TOKEN),
            Some(json!({
                "title": "Release plan",
                "kind": "code",
                "language": "html",
                "content": "<script>alert(1)</script>\n<h1>Draft</h1>"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let artifact = body_json(response).await;
    let artifact_id = artifact["id"].as_str().unwrap().to_owned();

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/artifacts/{artifact_id}/shares"),
            Some(TOKEN),
            Some(json!({ "expires_in_hours": 24 })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let created = body_json(response).await;
    let token = created["token"].as_str().unwrap().to_owned();
    let share_id = created["share"]["id"].as_str().unwrap().to_owned();
    assert_eq!(created["path"], format!("/artifact-shares/{token}"));
    assert!(created["share"]["expires_at"].is_string());

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/artifacts/{artifact_id}/shares"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await.as_array().unwrap().len(), 1);

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/artifact-shares/{token}"),
            None,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let html = String::from_utf8(body.to_vec()).unwrap();
    assert!(html.contains("Release plan"));
    assert!(html.contains("Lanting Canvas"));
    assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert!(!html.contains("<script>alert(1)</script>"));
    assert!(html.contains(&token));

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/artifact-shares/{token}/json"),
            None,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let profile = body_json(response).await;
    assert_eq!(profile["title"], "Release plan");
    assert_eq!(profile["kind"], "code");
    assert_eq!(profile["language"], "html");
    assert_eq!(
        profile["content"],
        "<script>alert(1)</script>\n<h1>Draft</h1>"
    );
    assert!(profile.get("session_id").is_none());

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/artifact-shares/{token}/import"),
            Some(TOKEN),
            Some(json!({})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let imported = body_json(response).await;
    assert_eq!(imported["session"]["title"], "Release plan");
    assert_eq!(imported["artifact"]["title"], "Release plan");
    assert_eq!(imported["artifact"]["version"], 1);
    assert_ne!(imported["artifact"]["id"], json!(artifact_id));
    assert_eq!(
        imported["artifact"]["content"],
        "<script>alert(1)</script>\n<h1>Draft</h1>"
    );

    let response = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/artifact-shares/{share_id}"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(body_json(response).await["revoked_at"].is_string());

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/artifact-shares/{token}"),
            None,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    let response = app
        .oneshot(request(
            "POST",
            &format!("/artifact-shares/{token}/import"),
            Some(TOKEN),
            Some(json!({})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}
