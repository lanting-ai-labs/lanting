//! Persistence layer for the lanting platform.
//!
//! This crate owns the SQL schema (`migrations/`), the role bootstrap script
//! (`sql/bootstrap_roles.sql`) and the repositories that read and write it.
//!
//! # Multi-tenancy
//!
//! Isolation is enforced by PostgreSQL row level security, not by the
//! repositories:
//!
//! * every tenant scoped table has `ENABLE` + `FORCE ROW LEVEL SECURITY` and a
//!   policy comparing `tenant_id` with `current_setting('app.tenant_id')`;
//! * the application connects as `lanting_app`, a role that neither owns the
//!   tables nor may bypass row level security;
//! * the only way to run a query is [`Store::begin_tenant`], which opens a
//!   transaction and installs `app.tenant_id` for the duration of that
//!   transaction. The pool is private, so there is no way to query around the
//!   policies.
//! * authenticated gateway requests use [`Store::begin_user`], which also
//!   installs the user and space role used by restrictive Project ACL policies.
//!
//! # Repositories
//!
//! `tenants`, `spaces`, `projects`, `sessions`, `messages`, `runs`,
//! `run_steps`, `events`, `usage` and `credentials` mirror the tables of the
//! same name. [`crypto`] seals the BYOK provider keys before `credentials`
//! writes them. `collections`, `documents` and `chunks` are the knowledge base
//! (migration `0003_knowledge.sql`): the dense and lexical ranking live here as
//! raw score queries, the fusion of the two lives in `lanting-knowledge`.
//!
//! # Example
//!
//! ```no_run
//! use lanting_store::{Store, messages, sessions};
//! use lanting_types::{Part, Role, SpaceId, TenantId};
//!
//! # async fn demo(store: &Store, tenant: TenantId, space: SpaceId) -> Result<(), lanting_store::StoreError> {
//! let mut tx = store.begin_tenant(tenant).await?;
//! let session = sessions::create(
//!     &mut tx,
//!     sessions::NewSession {
//!         space_id: space,
//!         project_id: None,
//!         title: "hello",
//!         temporary: false,
//!         group_chat: false,
//!         created_by_user_id: None,
//!     },
//! )
//! .await?;
//! messages::insert(
//!     &mut tx,
//!     messages::NewMessage {
//!         session_id: session.id,
//!         role: Role::User,
//!         parts: &[Part::Text { text: "hi".to_owned() }],
//!         run_id: None,
//!     },
//! )
//! .await?;
//! tx.commit().await?;
//! # Ok(())
//! # }
//! ```

use std::path::Path;
use std::time::Duration;

use lanting_types::TenantId;
use sqlx::PgPool;
use sqlx::migrate::Migrator;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

pub mod agent_actions;
pub mod agent_shares;
pub mod agent_store;
pub mod agents;
pub mod approvals;
pub mod artifact_comments;
pub mod artifact_exports;
pub mod artifact_shares;
pub mod artifacts;
pub mod audit;
pub mod audit_webhooks;
pub mod builder_profiles;
pub mod chunks;
pub mod collections;
pub mod compliance;
pub mod computers;
pub mod connector_bots;
pub mod credentials;
pub mod crypto;
pub mod documents;
pub mod environment_profiles;
pub mod environment_secrets;
pub mod error;
pub mod events;
pub mod feedback;
pub mod file_exports;
pub mod github_connections;
pub mod gitlab_connections;
pub mod goals;
pub mod group_chat;
pub mod hooks;
pub mod identities;
pub mod integrations;
pub mod invitations;
pub mod local_auth;
pub mod locked_chat;
pub mod media;
pub mod memberships;
pub mod memories;
pub mod merge;
pub mod messages;
pub mod model_configs;
pub mod model_services;
pub mod models;
pub mod notifications;
pub mod pats;
pub mod plans;
pub mod project_members;
pub mod project_shares;
pub mod projects;
pub mod prompts;
pub mod provisioning;
pub mod public_profiles;
pub mod pulse;
pub mod run_steps;
pub mod runs;
pub mod saml;
pub mod schedule;
pub mod scim_users;
pub mod service_accounts;
pub mod session_drafts;
pub mod sessions;
pub mod shares;
pub mod sites;
pub mod skill_bundles;
pub mod space_config;
pub mod spaces;
pub mod task_shares;
pub mod task_webhooks;
pub mod tasks;
pub mod tenants;
mod tx;
pub mod upgrade;
pub mod usage;
pub mod user_files;
pub mod users;
pub mod workspace_domains;
pub mod workspace_plugins;

pub use error::{Result, StoreError};
pub use file_exports::FileExportTokenRow;
pub use model_configs::{ModelConfigRow, ModelConfigSecret};
pub use models::{
    AgentHookRow, AgentId, AgentListingId, AgentListingMetricRow, AgentListingRow, AgentRow,
    AgentShareRow, AgentVersionRow, ApprovalId, ApprovalRow, ApprovalStatus, ArtifactCommentRow,
    ArtifactExportTokenRow, ArtifactRow, ArtifactShareRow, ArtifactVersionRow, AuditEventRow,
    AuditWebhookDeliveryRow, AuditWebhookRow, BuilderProfileRow, ChunkId, CitationRow,
    CollectionId, CollectionRow, ComputerId, ComputerRow, ComputerState, CredentialRow, DocumentId,
    DocumentRow, DocumentStatus, DocumentWithContent, EnvironmentProfileRow, EnvironmentSecretRow,
    EnvironmentSecretValue, EventRow, GeneratedMediaRow, GitHubConnectionRow, GitLabConnectionRow,
    GoalEventRow, GoalRow, GoalStepRow, InvitationRow, LockedChatPinRow, McpServerId, McpServerRow,
    McpUserOAuthAccountRow, MembershipRow, MemoryId, MemoryRow, MemoryScope, MessageFeedbackRow,
    MessageRow, NotificationRow, OidcIdentityRow, PlanRow, PlanStepRow, ProjectMemberRow,
    ProjectRow, ProjectShareRow, PromptTemplateRow, PublicProfileRow, PublicProfileSiteRow,
    PulseDigestRow, RunRow, SamlAuthCodeRow, SamlAuthRequestRow, ScheduledTaskRow, ScimUserRow,
    ScoredChunkRow, ServiceAccountRow, ServiceAccountTokenRow, SessionDraftRow, SessionRow,
    SessionShareRow, SessionSummaryRow, SiteRow, SkillId, SkillRow, SpaceRow, SpaceSettingsRow,
    StepRow, StepStatus, TaskShareRow, TaskWebhookRow, TenantRow, UsageRecordRow, UserFileId,
    UserFileRow, UserRow, WorkspaceDomainRow, WorkspacePluginRow,
};
pub use tx::TenantTx;

/// Connection pool settings.
#[derive(Clone, Debug)]
pub struct PoolSettings {
    /// Upper bound of connections the pool opens.
    pub max_connections: u32,
    /// Connections kept open even when idle.
    pub min_connections: u32,
    /// How long a checkout waits before it fails.
    pub acquire_timeout: Duration,
}

impl Default for PoolSettings {
    fn default() -> Self {
        Self {
            max_connections: 10,
            min_connections: 0,
            acquire_timeout: Duration::from_secs(30),
        }
    }
}

/// Handle to the Postgres database.
///
/// The pool is intentionally private: callers get a [`TenantTx`] from
/// [`Store::begin_tenant`] and nothing else, so no query can run outside of a
/// tenant context.
#[derive(Clone)]
pub struct Store {
    pool: PgPool,
}

impl Store {
    /// Connects with the default [`PoolSettings`].
    pub async fn connect(database_url: &str) -> Result<Self> {
        Self::connect_with(database_url, PoolSettings::default()).await
    }

    /// Connects with explicit pool settings.
    pub async fn connect_with(database_url: &str, settings: PoolSettings) -> Result<Self> {
        let options: PgConnectOptions = database_url.parse()?;
        let pool = PgPoolOptions::new()
            .max_connections(settings.max_connections)
            .min_connections(settings.min_connections)
            .acquire_timeout(settings.acquire_timeout)
            .connect_with(options)
            .await?;

        Ok(Self { pool })
    }

    /// Opens a transaction scoped to `tenant`.
    ///
    /// The transaction installs `app.tenant_id` with
    /// `set_config('app.tenant_id', $1, true)`. Because the setting is
    /// transaction local it is rolled back with the transaction and never
    /// leaks into the next checkout of the same pooled connection.
    pub async fn begin_tenant(&self, tenant: TenantId) -> Result<TenantTx<'_>> {
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "SELECT set_config('app.tenant_id', $1, true),
                    set_config('app.project_acl_bypass', 'on', true),
                    set_config('app.locked_chat_unlock_hash', '', true)",
        )
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await?;

        Ok(TenantTx::new(tx, tenant))
    }

    /// Opens a tenant transaction carrying an authenticated space member.
    ///
    /// The project ACL policies read `app.user_id`, `app.space_role`,
    /// `app.is_space_admin` and `app.project_acl_bypass`. These settings are
    /// transaction local like `app.tenant_id`, so a pooled connection cannot
    /// retain one request's identity for the next.
    pub async fn begin_user(
        &self,
        tenant: TenantId,
        user_id: lanting_types::UserId,
        space_role: lanting_authz::Role,
    ) -> Result<TenantTx<'_>> {
        self.begin_user_with_unlock(tenant, user_id, space_role, None)
            .await
    }

    /// Opens a user-scoped transaction with an optional locked-chat unlock
    /// token hash installed for restrictive RLS policies.
    pub async fn begin_user_with_unlock(
        &self,
        tenant: TenantId,
        user_id: lanting_types::UserId,
        space_role: lanting_authz::Role,
        locked_chat_unlock_hash: Option<&str>,
    ) -> Result<TenantTx<'_>> {
        let mut tx = self.pool.begin().await?;
        let is_space_admin = matches!(
            space_role,
            lanting_authz::Role::Owner | lanting_authz::Role::Admin
        );
        sqlx::query(
            "SELECT set_config('app.tenant_id', $1, true),
                    set_config('app.user_id', $2, true),
                    set_config('app.space_role', $3, true),
                    set_config('app.is_space_admin', $4, true),
                    set_config('app.project_acl_bypass', 'off', true),
                    set_config('app.locked_chat_unlock_hash', $5, true)",
        )
        .bind(tenant.to_string())
        .bind(user_id.to_string())
        .bind(space_role.as_db())
        .bind(if is_space_admin { "on" } else { "off" })
        .bind(locked_chat_unlock_hash.unwrap_or(""))
        .execute(&mut *tx)
        .await?;

        Ok(TenantTx::new(tx, tenant))
    }

    /// Applies the migrations in `migrations/`.
    ///
    /// Migrations need DDL privileges, so this has to run with the owner role
    /// (`lanting_owner`), never with the application role. The directory is
    /// resolved relative to the crate at build time, which is what the local
    /// development flow needs; production deployments usually apply the same
    /// files with a dedicated migration job.
    pub async fn migrate(&self) -> Result<()> {
        let dir = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/migrations"));
        Migrator::new(dir).await?.run(&self.pool).await?;

        Ok(())
    }

    /// Checks that PostgreSQL is reachable through the application pool.
    pub async fn ping(&self) -> Result<()> {
        sqlx::query_scalar::<_, i32>("SELECT 1")
            .fetch_one(&self.pool)
            .await?;
        Ok(())
    }
}
