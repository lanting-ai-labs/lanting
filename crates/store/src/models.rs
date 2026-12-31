//! Row types returned by the repositories.
//!
//! Every struct mirrors one table one to one, so `SELECT *` / `RETURNING *`
//! can be mapped by column name. Decoding is done with hand written
//! [`sqlx::FromRow`] implementations (no `query!` macro, the workspace builds
//! offline without a database).

use std::collections::BTreeMap;

use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use lanting_authz::Role as MembershipRole;
use lanting_types::{
    EventSeq, MessageId, Part, ProjectId, Role, RunId, RunStatus, SessionId, SpaceId, StepId,
    TenantId, UserId,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::types::Json;
use uuid::Uuid;

/// Implements [`sqlx::FromRow`] for a row struct.
///
/// Every field is given as an expression evaluated with the `PgRow` bound to
/// `row`, which keeps the conversion (newtype, enum, JSON wrapper) visible at
/// the declaration site.
macro_rules! pg_row {
    ($ty:ty, |$row:ident| { $($field:ident : $expr:expr),* $(,)? }) => {
        impl<'r> sqlx::FromRow<'r, sqlx::postgres::PgRow> for $ty {
            fn from_row(
                $row: &'r sqlx::postgres::PgRow,
            ) -> ::std::result::Result<Self, sqlx::Error> {
                #[allow(unused_imports)]
                use sqlx::Row as _;

                Ok(Self {
                    $($field: $expr,)*
                })
            }
        }
    };
}

/// Declares a `Uuid` newtype for a knowledge entity.
///
/// `lanting-types` owns the identifiers the whole platform shares; the
/// knowledge base arrived after it, so its identifiers live next to the rows
/// that carry them instead of widening the shared type crate.
macro_rules! uuid_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(
            Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(Uuid);

        impl $name {
            /// Wraps a raw [`Uuid`].
            pub const fn new(id: Uuid) -> Self {
                Self(id)
            }

            /// Returns the underlying [`Uuid`].
            pub const fn into_inner(self) -> Uuid {
                self.0
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                std::fmt::Display::fmt(&self.0, f)
            }
        }

        impl std::str::FromStr for $name {
            type Err = uuid::Error;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                s.parse::<Uuid>().map(Self)
            }
        }
    };
}

uuid_id!(
    /// Identifies a knowledge collection.
    CollectionId
);
uuid_id!(
    /// Identifies an ingested document.
    DocumentId
);
uuid_id!(
    /// Identifies one chunk of a document.
    ChunkId
);
uuid_id!(
    /// Identifies a remote computer (a cloud desktop container).
    ComputerId
);
uuid_id!(
    /// Identifies one durable tool approval request.
    ApprovalId
);
uuid_id!(
    /// Identifies one long-term memory.
    MemoryId
);
uuid_id!(
    /// Identifies one reusable agent definition.
    AgentId
);
uuid_id!(
    /// Identifies one registered MCP server.
    McpServerId
);
uuid_id!(
    /// Identifies one imported skill.
    SkillId
);
uuid_id!(
    /// Identifies one public Agent Store listing.
    AgentListingId
);
uuid_id!(
    /// Identifies one personal file library item.
    UserFileId
);

/// Scope of a memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryScope {
    /// Private to one user.
    User,
    /// Shared across a space.
    Space,
    /// Bound to one project.
    Project,
}

impl MemoryScope {
    /// Database value.
    pub const fn as_db(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Space => "space",
            Self::Project => "project",
        }
    }

    /// Parses a database value.
    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "user" => Some(Self::User),
            "space" => Some(Self::Space),
            "project" => Some(Self::Project),
            _ => None,
        }
    }
}

/// Decision state of a tool approval.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStatus {
    /// Waiting for a user decision.
    Pending,
    /// Approved for execution.
    Approved,
    /// Refused by the user.
    Denied,
}

impl ApprovalStatus {
    /// Value stored in `tool_approvals.status`.
    pub const fn as_db(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Denied => "denied",
        }
    }

    /// Parses a stored status.
    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "pending" => Some(Self::Pending),
            "approved" => Some(Self::Approved),
            "denied" => Some(Self::Denied),
            _ => None,
        }
    }
}

/// Lifecycle state of one document (`documents.status`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocumentStatus {
    /// Uploaded, waiting for the worker.
    Pending,
    /// Claimed by the worker, being chunked and embedded.
    Indexing,
    /// Chunked, embedded and searchable.
    Ready,
    /// Ingestion failed; the reason is in `documents.error`.
    Failed,
}

impl DocumentStatus {
    /// The value stored in `documents.status`.
    pub const fn as_db(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Indexing => "indexing",
            Self::Ready => "ready",
            Self::Failed => "failed",
        }
    }

    fn from_db(value: &str) -> Result<Self, sqlx::Error> {
        match value {
            "pending" => Ok(Self::Pending),
            "indexing" => Ok(Self::Indexing),
            "ready" => Ok(Self::Ready),
            "failed" => Ok(Self::Failed),
            other => Err(decode_error("documents.status", other)),
        }
    }
}

/// Maps a [`Role`] to the value stored in `messages.role`.
pub(crate) fn role_to_db(role: Role) -> &'static str {
    match role {
        Role::System => "system",
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::Tool => "tool",
    }
}

fn role_from_db(value: &str) -> Result<Role, sqlx::Error> {
    match value {
        "system" => Ok(Role::System),
        "user" => Ok(Role::User),
        "assistant" => Ok(Role::Assistant),
        "tool" => Ok(Role::Tool),
        other => Err(decode_error("messages.role", other)),
    }
}

pub(crate) fn membership_role_from_db(value: &str) -> Result<MembershipRole, sqlx::Error> {
    MembershipRole::from_db(value).ok_or_else(|| decode_error("memberships.role", value))
}

fn membership_role_from_row(row: &sqlx::postgres::PgRow) -> Result<MembershipRole, sqlx::Error> {
    use sqlx::Row as _;
    let value: String = row.try_get("role")?;
    membership_role_from_db(&value)
}

/// Maps a [`RunStatus`] to the value stored in `runs.status`.
pub(crate) fn run_status_to_db(status: RunStatus) -> &'static str {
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

fn run_status_from_db(value: &str) -> Result<RunStatus, sqlx::Error> {
    match value {
        "queued" => Ok(RunStatus::Queued),
        "streaming" => Ok(RunStatus::Streaming),
        "tool_call" => Ok(RunStatus::ToolCall),
        "waiting_approval" => Ok(RunStatus::WaitingApproval),
        "completed" => Ok(RunStatus::Completed),
        "failed" => Ok(RunStatus::Failed),
        "cancelled" => Ok(RunStatus::Cancelled),
        other => Err(decode_error("runs.status", other)),
    }
}

/// Lifecycle state of one step of a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StepStatus {
    /// Created, not started.
    Pending,
    /// Currently executing.
    Running,
    /// Finished successfully.
    Succeeded,
    /// Finished with an error.
    Failed,
    /// Cancelled before finishing.
    Cancelled,
}

impl StepStatus {
    /// The value stored in `run_steps.status`.
    pub const fn as_db(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    fn from_db(value: &str) -> Result<Self, sqlx::Error> {
        match value {
            "pending" => Ok(Self::Pending),
            "running" => Ok(Self::Running),
            "succeeded" => Ok(Self::Succeeded),
            "failed" => Ok(Self::Failed),
            "cancelled" => Ok(Self::Cancelled),
            other => Err(decode_error("run_steps.status", other)),
        }
    }
}

fn decode_error(column: &str, value: &str) -> sqlx::Error {
    sqlx::Error::Decode(format!("unexpected value {value:?} in {column}").into())
}

fn approval_status_from_db(value: &str) -> Result<ApprovalStatus, sqlx::Error> {
    ApprovalStatus::from_db(value).ok_or_else(|| decode_error("tool_approvals.status", value))
}

/// Lifecycle state of one remote computer (`computers.state`).
///
/// The transition rules live in `lanting-computer` (`can_transition`); this
/// enum only mirrors the `CHECK` constraint of the column, like
/// [`DocumentStatus`] does for `documents.status`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComputerState {
    /// Container requested, not ready to serve a terminal yet.
    Provisioning,
    /// Container is running and accepts a terminal.
    Ready,
    /// Container is running but nobody is connected.
    Idle,
    /// Container stopped, the workspace volume is kept.
    Suspended,
    /// Container stopped and the computer deleted; the row is kept for
    /// idempotent deletes and audit.
    Destroyed,
}

impl ComputerState {
    /// The value stored in `computers.state`.
    pub const fn as_db(self) -> &'static str {
        match self {
            Self::Provisioning => "provisioning",
            Self::Ready => "ready",
            Self::Idle => "idle",
            Self::Suspended => "suspended",
            Self::Destroyed => "destroyed",
        }
    }

    /// Parses a `computers.state` value, returning `None` for anything the
    /// schema would reject.
    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "provisioning" => Some(Self::Provisioning),
            "ready" => Some(Self::Ready),
            "idle" => Some(Self::Idle),
            "suspended" => Some(Self::Suspended),
            "destroyed" => Some(Self::Destroyed),
            _ => None,
        }
    }
}

/// Decodes `computers.state` for the row mapping, mirroring
/// `documents.status`.
fn computer_state_from_db(value: &str) -> Result<ComputerState, sqlx::Error> {
    ComputerState::from_db(value).ok_or_else(|| decode_error("computers.state", value))
}

/// A row of `tenants`.
#[derive(Clone, Debug, PartialEq)]
pub struct TenantRow {
    /// Tenant identifier.
    pub id: TenantId,
    /// URL safe, globally unique short name.
    pub slug: String,
    /// Human readable name.
    pub name: String,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
}

pg_row!(TenantRow, |row| {
    id: TenantId::new(row.try_get("id")?),
    slug: row.try_get("slug")?,
    name: row.try_get("name")?,
    created_at: row.try_get("created_at")?,
});

/// A row of `spaces`.
#[derive(Clone, Debug, PartialEq)]
pub struct SpaceRow {
    /// Space identifier.
    pub id: SpaceId,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Human readable name.
    pub name: String,
    /// Optional description shown in the workspace picker.
    pub description: String,
    /// Parent space for inherited team configuration.
    pub parent_space_id: Option<SpaceId>,
    /// Whether the space inherits its parent's model, MCP, skill and plugin config.
    pub inherit_from_parent: bool,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
}

pg_row!(SpaceRow, |row| {
    id: SpaceId::new(row.try_get("id")?),
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    name: row.try_get("name")?,
    description: row.try_get("description")?,
    parent_space_id: row
        .try_get::<Option<Uuid>, _>("parent_space_id")?
        .map(SpaceId::new),
    inherit_from_parent: row.try_get("inherit_from_parent")?,
    created_at: row.try_get("created_at")?,
});

/// A global user account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserRow {
    /// User identifier.
    pub id: UserId,
    /// Unique email address.
    pub email: String,
    /// Human-readable display name.
    pub display_name: String,
    /// Client preferences stored as a JSON object.
    pub preferences: Value,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

pg_row!(UserRow, |row| {
    id: UserId::new(row.try_get("id")?),
    email: row.try_get("email")?,
    display_name: row.try_get("display_name")?,
    preferences: row.try_get("preferences")?,
    created_at: row.try_get("created_at")?,
});

/// A membership joined with its user and space display fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MembershipRow {
    /// Tenant of the membership.
    pub tenant_id: TenantId,
    /// Space of the membership.
    pub space_id: SpaceId,
    /// Space display name.
    pub space_name: String,
    /// Space description.
    pub space_description: String,
    /// Parent space of the membership's space.
    pub space_parent_space_id: Option<SpaceId>,
    /// Whether the membership's space inherits parent configuration.
    pub space_inherit_from_parent: bool,
    /// Member user identifier.
    pub user_id: UserId,
    /// Member email.
    pub email: String,
    /// Member display name.
    pub display_name: String,
    /// Role inside the space.
    pub role: MembershipRole,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

pg_row!(MembershipRow, |row| {
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    space_name: row.try_get("space_name")?,
    space_description: row.try_get("space_description")?,
    space_parent_space_id: row
        .try_get::<Option<Uuid>, _>("space_parent_space_id")?
        .map(SpaceId::new),
    space_inherit_from_parent: row.try_get("space_inherit_from_parent")?,
    user_id: UserId::new(row.try_get("user_id")?),
    email: row.try_get("email")?,
    display_name: row.try_get("display_name")?,
    role: membership_role_from_db(row.try_get("role")?)?,
    created_at: row.try_get("created_at")?,
});

/// A server-delivered workspace plugin descriptor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspacePluginRow {
    /// Plugin row identifier.
    pub id: Uuid,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space that owns the descriptor.
    pub space_id: SpaceId,
    /// Stable extension/plugin identifier.
    pub plugin_id: String,
    /// Human-readable name.
    pub name: String,
    /// Optional version string.
    pub version: String,
    /// Optional description.
    pub description: String,
    /// Signed extension manifest/feed URL.
    pub manifest_url: Option<String>,
    /// Declarative custom plugin manifest, including composer commands.
    pub manifest: Value,
    /// Whether the plugin is enabled.
    pub enabled: bool,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

pg_row!(WorkspacePluginRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    plugin_id: row.try_get("plugin_id")?,
    name: row.try_get("name")?,
    version: row.try_get("version")?,
    description: row.try_get("description")?,
    manifest_url: row.try_get("manifest_url")?,
    manifest: row.try_get("manifest")?,
    enabled: row.try_get("enabled")?,
    created_at: row.try_get("created_at")?,
    updated_at: row.try_get("updated_at")?,
});

/// Local password credential and onboarding status for one user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalCredentialRow {
    /// User identifier.
    pub user_id: UserId,
    /// Tenant the local account belongs to.
    pub tenant_id: TenantId,
    /// Argon2 PHC password hash.
    pub password_hash: String,
    /// Whether the user must choose a new password before continuing.
    pub must_change_password: bool,
    /// Whether the first-login workspace setup wizard has been completed.
    pub setup_completed: bool,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

pg_row!(LocalCredentialRow, |row| {
    user_id: UserId::new(row.try_get("user_id")?),
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    password_hash: row.try_get("password_hash")?,
    must_change_password: row.try_get("must_change_password")?,
    setup_completed: row.try_get("setup_completed")?,
    updated_at: row.try_get("updated_at")?,
});

/// One opaque password-login session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthSessionRow {
    /// Session identifier.
    pub id: Uuid,
    /// Tenant of the authenticated user.
    pub tenant_id: TenantId,
    /// Authenticated user.
    pub user_id: UserId,
    /// SHA-256 hash of the bearer token.
    pub token_hash: String,
    /// Session expiry.
    pub expires_at: DateTime<Utc>,
    /// Revocation timestamp.
    pub revoked_at: Option<DateTime<Utc>>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

pg_row!(AuthSessionRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    user_id: UserId::new(row.try_get("user_id")?),
    token_hash: row.try_get("token_hash")?,
    expires_at: row.try_get("expires_at")?,
    revoked_at: row.try_get("revoked_at")?,
    created_at: row.try_get("created_at")?,
});

/// A SCIM directory entry joined with the local user and membership state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScimUserRow {
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space managed by the SCIM token.
    pub space_id: SpaceId,
    /// Local user identifier exposed as the SCIM resource id.
    pub user_id: UserId,
    /// Stable identifier supplied by the identity provider.
    pub external_id: Option<String>,
    /// Normalized userName returned to the identity provider.
    pub user_name: String,
    /// Human-readable display name.
    pub display_name: String,
    /// Effective role, preferring the live membership when one exists.
    pub role: MembershipRole,
    /// Whether the account can currently access the space.
    pub active: bool,
    /// Directory provisioning timestamp.
    pub created_at: DateTime<Utc>,
    /// Last profile or activation update.
    pub updated_at: DateTime<Utc>,
}

pg_row!(ScimUserRow, |row| {
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    user_id: UserId::new(row.try_get("user_id")?),
    external_id: row.try_get("external_id")?,
    user_name: row.try_get("user_name")?,
    display_name: row.try_get("display_name")?,
    role: membership_role_from_db(row.try_get("role")?)?,
    active: row.try_get("active")?,
    created_at: row.try_get("created_at")?,
    updated_at: row.try_get("updated_at")?,
});

/// An external OIDC identity bound to a user in one tenant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OidcIdentityRow {
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Local user identifier.
    pub user_id: UserId,
    /// OIDC issuer.
    pub issuer: String,
    /// Stable OIDC subject.
    pub subject: String,
    /// Last known email.
    pub email: Option<String>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

pg_row!(OidcIdentityRow, |row| {
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    user_id: UserId::new(row.try_get("user_id")?),
    issuer: row.try_get("issuer")?,
    subject: row.try_get("subject")?,
    email: row.try_get("email")?,
    created_at: row.try_get("created_at")?,
    updated_at: row.try_get("updated_at")?,
});

/// An email invitation to one space.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InvitationRow {
    /// Invitation identifier.
    pub id: Uuid,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space the invitee joins.
    pub space_id: SpaceId,
    /// Invited email.
    pub email: String,
    /// Role granted on acceptance.
    pub role: MembershipRole,
    /// SHA-256 hash of the one-time token.
    pub token_hash: String,
    /// User that created the invitation.
    pub created_by: Option<UserId>,
    /// User that accepted it.
    pub accepted_by: Option<UserId>,
    /// Expiry timestamp.
    pub expires_at: DateTime<Utc>,
    /// Acceptance timestamp.
    pub accepted_at: Option<DateTime<Utc>>,
    /// Revocation timestamp.
    pub revoked_at: Option<DateTime<Utc>>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

pg_row!(InvitationRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    email: row.try_get("email")?,
    role: membership_role_from_db(row.try_get("role")?)?,
    token_hash: row.try_get("token_hash")?,
    created_by: row.try_get::<Option<Uuid>, _>("created_by")?.map(UserId::new),
    accepted_by: row.try_get::<Option<Uuid>, _>("accepted_by")?.map(UserId::new),
    expires_at: row.try_get("expires_at")?,
    accepted_at: row.try_get("accepted_at")?,
    revoked_at: row.try_get("revoked_at")?,
    created_at: row.try_get("created_at")?,
});

/// One append-only audit event.
#[derive(Clone, Debug, PartialEq)]
pub struct AuditEventRow {
    /// Monotonic event identifier.
    pub id: i64,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space where the action happened.
    pub space_id: SpaceId,
    /// Acting user, when known.
    pub user_id: Option<UserId>,
    /// Stable action name.
    pub action: String,
    /// Resource identifier or type.
    pub resource: String,
    /// Non-secret structured metadata.
    pub metadata: Value,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

pg_row!(AuditEventRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    user_id: row.try_get::<Option<Uuid>, _>("user_id")?.map(UserId::new),
    action: row.try_get("action")?,
    resource: row.try_get("resource")?,
    metadata: row.try_get("metadata")?,
    created_at: row.try_get("created_at")?,
});

/// Configuration and delivery health for one workspace audit webhook.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditWebhookRow {
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Workspace receiving audit events.
    pub space_id: SpaceId,
    /// Whether new audit events should be queued.
    pub enabled: bool,
    /// Destination URL.
    pub endpoint: String,
    /// Sealed HMAC signing secret.
    pub secret_ciphertext: Vec<u8>,
    /// AEAD nonce for the signing secret.
    pub secret_nonce: Vec<u8>,
    /// Administrator who configured the endpoint.
    pub created_by_user_id: Option<UserId>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
    /// Most recent successful delivery.
    pub last_delivery_at: Option<DateTime<Utc>>,
    /// Most recent delivery error.
    pub last_error: Option<String>,
    /// Consecutive failed delivery attempts.
    pub consecutive_failures: i32,
}

pg_row!(AuditWebhookRow, |row| {
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    enabled: row.try_get("enabled")?,
    endpoint: row.try_get("endpoint")?,
    secret_ciphertext: row.try_get("secret_ciphertext")?,
    secret_nonce: row.try_get("secret_nonce")?,
    created_by_user_id: row
        .try_get::<Option<Uuid>, _>("created_by_user_id")?
        .map(UserId::new),
    created_at: row.try_get("created_at")?,
    updated_at: row.try_get("updated_at")?,
    last_delivery_at: row.try_get("last_delivery_at")?,
    last_error: row.try_get("last_error")?,
    consecutive_failures: row.try_get("consecutive_failures")?,
});

/// One claimed audit webhook delivery joined with its event and endpoint.
#[derive(Clone, Debug, PartialEq)]
pub struct AuditWebhookDeliveryRow {
    /// Outbox identifier.
    pub id: Uuid,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Workspace that owns the webhook.
    pub space_id: SpaceId,
    /// Audit event identifier.
    pub audit_event_id: i64,
    /// Destination URL.
    pub endpoint: String,
    /// Sealed HMAC signing secret.
    pub secret_ciphertext: Vec<u8>,
    /// AEAD nonce for the signing secret.
    pub secret_nonce: Vec<u8>,
    /// Acting user, when known.
    pub user_id: Option<UserId>,
    /// Stable audit action.
    pub action: String,
    /// Resource identifier or type.
    pub resource: String,
    /// Non-secret event metadata.
    pub metadata: Value,
    /// Audit event creation timestamp.
    pub event_created_at: DateTime<Utc>,
    /// Delivery attempts including the current claim.
    pub attempts: i32,
    /// Earliest next delivery attempt.
    pub next_attempt_at: DateTime<Utc>,
    /// Successful delivery timestamp.
    pub delivered_at: Option<DateTime<Utc>>,
    /// Terminal failure timestamp.
    pub failed_at: Option<DateTime<Utc>>,
    /// Last HTTP response status.
    pub last_http_status: Option<i32>,
    /// Last delivery error.
    pub last_error: Option<String>,
    /// Outbox creation timestamp.
    pub created_at: DateTime<Utc>,
}

pg_row!(AuditWebhookDeliveryRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    audit_event_id: row.try_get("audit_event_id")?,
    endpoint: row.try_get("endpoint")?,
    secret_ciphertext: row.try_get("secret_ciphertext")?,
    secret_nonce: row.try_get("secret_nonce")?,
    user_id: row.try_get::<Option<Uuid>, _>("user_id")?.map(UserId::new),
    action: row.try_get("action")?,
    resource: row.try_get("resource")?,
    metadata: row.try_get("metadata")?,
    event_created_at: row.try_get("event_created_at")?,
    attempts: row.try_get("attempts")?,
    next_attempt_at: row.try_get("next_attempt_at")?,
    delivered_at: row.try_get("delivered_at")?,
    failed_at: row.try_get("failed_at")?,
    last_http_status: row.try_get("last_http_status")?,
    last_error: row.try_get("last_error")?,
    created_at: row.try_get("created_at")?,
});

/// A row of `sessions`.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionRow {
    /// Session identifier.
    pub id: SessionId,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space the session lives in.
    pub space_id: SpaceId,
    /// Optional project the session belongs to.
    pub project_id: Option<ProjectId>,
    /// Title shown in the sidebar.
    pub title: String,
    /// Whether the session is pinned.
    pub pinned: bool,
    /// Whether the session is archived.
    pub archived: bool,
    /// Whether the session is temporary and hidden from history.
    pub temporary: bool,
    /// Whether this is a shared group conversation.
    pub group_chat: bool,
    /// Whether the conversation is hidden behind the account PIN.
    pub locked: bool,
    /// When the conversation was locked.
    pub locked_at: Option<DateTime<Utc>>,
    /// User who created the session, used for per-user custom instructions.
    pub created_by_user_id: Option<UserId>,
    /// Root conversation this session branches from, when it is a branch.
    pub parent_session_id: Option<SessionId>,
    /// Message replaced at the branch point, when known.
    pub branch_point_message_id: Option<MessageId>,
    /// Number of copied messages before the branch point.
    pub branch_point_index: Option<i32>,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
    /// Last modification timestamp (UTC).
    pub updated_at: DateTime<Utc>,
}

pg_row!(SessionRow, |row| {
    id: SessionId::new(row.try_get("id")?),
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    project_id: row.try_get::<Option<Uuid>, _>("project_id")?.map(ProjectId::new),
    title: row.try_get("title")?,
    pinned: row.try_get("pinned")?,
    archived: row.try_get("archived")?,
    temporary: row.try_get("temporary")?,
    group_chat: row.try_get("group_chat")?,
    locked: row.try_get("locked")?,
    locked_at: row.try_get("locked_at")?,
    created_by_user_id: row
        .try_get::<Option<Uuid>, _>("created_by_user_id")?
        .map(UserId::new),
    parent_session_id: row
        .try_get::<Option<Uuid>, _>("parent_session_id")?
        .map(SessionId::new),
    branch_point_message_id: row
        .try_get::<Option<Uuid>, _>("branch_point_message_id")?
        .map(MessageId::new),
    branch_point_index: row.try_get("branch_point_index")?,
    created_at: row.try_get("created_at")?,
    updated_at: row.try_get("updated_at")?,
});

/// A user's locked-chat PIN state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockedChatPinRow {
    /// Owning user.
    pub user_id: UserId,
    /// Argon2 PHC hash of the 4-digit PIN.
    pub pin_hash: String,
    /// Consecutive failed attempts in the current throttle window.
    pub failed_attempts: i32,
    /// Temporary lockout after repeated failures.
    pub locked_until: Option<DateTime<Utc>>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

pg_row!(LockedChatPinRow, |row| {
    user_id: UserId::new(row.try_get("user_id")?),
    pin_hash: row.try_get("pin_hash")?,
    failed_attempts: row.try_get("failed_attempts")?,
    locked_until: row.try_get("locked_until")?,
    created_at: row.try_get("created_at")?,
    updated_at: row.try_get("updated_at")?,
});

/// One OAuth account connected to an MCP server by a user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpUserOAuthAccountRow {
    /// Connection identifier.
    pub id: Uuid,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space containing the MCP server.
    pub space_id: SpaceId,
    /// Connected MCP server.
    pub mcp_server_id: McpServerId,
    /// User who owns this grant.
    pub user_id: UserId,
    /// User-visible connection label.
    pub label: String,
    /// Optional non-secret account hint such as an email domain.
    pub account_hint: String,
    /// Sealed OAuth token JSON.
    pub oauth: serde_json::Value,
    /// Whether this account is selected by default for runs.
    pub is_default: bool,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

pg_row!(McpUserOAuthAccountRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    mcp_server_id: McpServerId::new(row.try_get("mcp_server_id")?),
    user_id: UserId::new(row.try_get("user_id")?),
    label: row.try_get("label")?,
    account_hint: row.try_get("account_hint")?,
    oauth: row.try_get("oauth")?,
    is_default: row.try_get("is_default")?,
    created_at: row.try_get("created_at")?,
    updated_at: row.try_get("updated_at")?,
});

/// One user's redacted GitHub connection metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubConnectionRow {
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space where the connection is available.
    pub space_id: SpaceId,
    /// User who owns the token.
    pub user_id: UserId,
    /// GitHub login.
    pub login: String,
    /// Optional GitHub display name.
    pub display_name: String,
    /// Optional GitHub avatar URL.
    pub avatar_url: String,
    /// Normalized GitHub REST API base URL.
    pub base_url: String,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

pg_row!(GitHubConnectionRow, |row| {
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    user_id: UserId::new(row.try_get("user_id")?),
    login: row.try_get("login")?,
    display_name: row.try_get("display_name")?,
    avatar_url: row.try_get("avatar_url")?,
    base_url: row.try_get("base_url")?,
    created_at: row.try_get("created_at")?,
    updated_at: row.try_get("updated_at")?,
});

/// One user's redacted GitLab connection metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitLabConnectionRow {
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space where the connection is available.
    pub space_id: SpaceId,
    /// User who owns the token.
    pub user_id: UserId,
    /// GitLab username.
    pub login: String,
    /// Optional GitLab display name.
    pub display_name: String,
    /// Optional GitLab avatar URL.
    pub avatar_url: String,
    /// Normalized GitLab API base URL.
    pub base_url: String,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

pg_row!(GitLabConnectionRow, |row| {
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    user_id: UserId::new(row.try_get("user_id")?),
    login: row.try_get("login")?,
    display_name: row.try_get("display_name")?,
    avatar_url: row.try_get("avatar_url")?,
    base_url: row.try_get("base_url")?,
    created_at: row.try_get("created_at")?,
    updated_at: row.try_get("updated_at")?,
});

/// One non-human workspace identity.
#[derive(Clone, Debug, PartialEq)]
pub struct ServiceAccountRow {
    pub id: Uuid,
    pub tenant_id: TenantId,
    pub space_id: SpaceId,
    pub user_id: UserId,
    pub name: String,
    pub role: MembershipRole,
    pub enabled: bool,
    pub created_by_user_id: Option<UserId>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

pg_row!(ServiceAccountRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    user_id: UserId::new(row.try_get("user_id")?),
    name: row.try_get("name")?,
    role: membership_role_from_row(row)?,
    enabled: row.try_get("enabled")?,
    created_by_user_id: row
        .try_get::<Option<Uuid>, _>("created_by_user_id")?
        .map(UserId::new),
    created_at: row.try_get("created_at")?,
    updated_at: row.try_get("updated_at")?,
});

/// One service-account access token without plaintext material.
#[derive(Clone, Debug, PartialEq)]
pub struct ServiceAccountTokenRow {
    pub id: Uuid,
    pub tenant_id: TenantId,
    pub space_id: SpaceId,
    pub service_account_id: Uuid,
    pub name: String,
    pub scopes: Vec<String>,
    pub expires_at: DateTime<Utc>,
    pub created_by_user_id: Option<UserId>,
    pub created_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
}

pg_row!(ServiceAccountTokenRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    service_account_id: row.try_get("service_account_id")?,
    name: row.try_get("name")?,
    scopes: row.try_get("scopes")?,
    expires_at: row.try_get("expires_at")?,
    created_by_user_id: row
        .try_get::<Option<Uuid>, _>("created_by_user_id")?
        .map(UserId::new),
    created_at: row.try_get("created_at")?,
    revoked_at: row.try_get("revoked_at")?,
});

/// One reusable cloud-computer environment profile.
#[derive(Clone, Debug, PartialEq)]
pub struct EnvironmentProfileRow {
    pub id: Uuid,
    pub tenant_id: TenantId,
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
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

pg_row!(EnvironmentProfileRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    name: row.try_get("name")?,
    description: row.try_get("description")?,
    image: row.try_get("image")?,
    cpu_limit: row.try_get("cpu_limit")?,
    memory_mb: row.try_get("memory_mb")?,
    install_script: row.try_get("install_script")?,
    start_script: row.try_get("start_script")?,
    env_vars: row.try_get::<Json<BTreeMap<String, String>>, _>("env_vars")?.0,
    required_secrets: row.try_get("required_secrets")?,
    network_secrets: row.try_get("network_secrets")?,
    vpn_secret: row.try_get("vpn_secret")?,
    allowed_hosts: row.try_get("allowed_hosts")?,
    published: row.try_get("published")?,
    visibility: row.try_get("visibility")?,
    created_by_user_id: row
        .try_get::<Option<Uuid>, _>("created_by_user_id")?
        .map(UserId::new),
    created_at: row.try_get("created_at")?,
    updated_at: row.try_get("updated_at")?,
});

/// Metadata of one personal environment secret. Ciphertext is deliberately
/// absent so listing paths cannot leak secret material.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvironmentSecretRow {
    pub id: Uuid,
    pub tenant_id: TenantId,
    pub space_id: SpaceId,
    pub user_id: UserId,
    pub name: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

pg_row!(EnvironmentSecretRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    user_id: UserId::new(row.try_get("user_id")?),
    name: row.try_get("name")?,
    created_at: row.try_get("created_at")?,
    updated_at: row.try_get("updated_at")?,
});

/// Sealed value of one personal environment secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvironmentSecretValue {
    pub name: String,
    pub ciphertext: Vec<u8>,
    pub nonce: Vec<u8>,
}

pg_row!(EnvironmentSecretValue, |row| {
    name: row.try_get("name")?,
    ciphertext: row.try_get("ciphertext")?,
    nonce: row.try_get("nonce")?,
});

/// One managed lifecycle hook.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentHookRow {
    /// Hook identifier.
    pub id: Uuid,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Owning space.
    pub space_id: SpaceId,
    /// Stable display name.
    pub name: String,
    /// Lifecycle event name.
    pub event: String,
    /// Optional regex matcher.
    pub matcher: String,
    /// `mcp_tool` or `command`.
    pub handler_type: String,
    /// MCP server name.
    pub server_name: Option<String>,
    /// MCP tool name.
    pub tool_name: Option<String>,
    /// Shell command for command handlers.
    pub command: Option<String>,
    /// Tool argument template.
    pub input_template: Value,
    /// Per-hook timeout in seconds.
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

pg_row!(AgentHookRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    name: row.try_get("name")?,
    event: row.try_get("event")?,
    matcher: row.try_get("matcher")?,
    handler_type: row.try_get("handler_type")?,
    server_name: row.try_get("server_name")?,
    tool_name: row.try_get("tool_name")?,
    command: row.try_get("command")?,
    input_template: row.try_get("input_template")?,
    timeout_secs: row.try_get("timeout_secs")?,
    enabled: row.try_get("enabled")?,
    created_by_user_id: UserId::new(row.try_get("created_by_user_id")?),
    created_at: row.try_get("created_at")?,
    updated_at: row.try_get("updated_at")?,
});

/// One user's private composer draft for a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionDraftRow {
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space containing the session.
    pub space_id: SpaceId,
    /// Session the draft belongs to.
    pub session_id: SessionId,
    /// User who owns the private draft.
    pub user_id: UserId,
    /// Unsent composer text.
    pub text: String,
    /// Last save timestamp.
    pub updated_at: DateTime<Utc>,
}

pg_row!(SessionDraftRow, |row| {
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    session_id: SessionId::new(row.try_get("session_id")?),
    user_id: UserId::new(row.try_get("user_id")?),
    text: row.try_get("text")?,
    updated_at: row.try_get("updated_at")?,
});

/// A row of `session_shares`.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionShareRow {
    /// Share identifier.
    pub id: Uuid,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space containing the shared session.
    pub space_id: SpaceId,
    /// Shared session.
    pub session_id: SessionId,
    /// User who created the link, when known.
    pub created_by_user_id: Option<UserId>,
    /// SHA-256 hash of the public token.
    pub token_hash: String,
    /// Optional expiry.
    pub expires_at: Option<DateTime<Utc>>,
    /// Revocation timestamp.
    pub revoked_at: Option<DateTime<Utc>>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

/// A row of `agent_shares`.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentShareRow {
    /// Share identifier.
    pub id: Uuid,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space containing the shared agent.
    pub space_id: SpaceId,
    /// Shared agent.
    pub agent_id: AgentId,
    /// User who created the share, when known.
    pub created_by_user_id: Option<UserId>,
    /// SHA-256 hash of the public token.
    pub token_hash: String,
    /// Optional expiry.
    pub expires_at: Option<DateTime<Utc>>,
    /// Revocation timestamp.
    pub revoked_at: Option<DateTime<Utc>>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

/// A row of `project_shares`.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectShareRow {
    /// Share identifier.
    pub id: Uuid,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space containing the shared Project.
    pub space_id: SpaceId,
    /// Shared Project.
    pub project_id: ProjectId,
    /// User who created the share, when known.
    pub created_by_user_id: Option<UserId>,
    /// SHA-256 hash of the public token.
    pub token_hash: String,
    /// Optional expiry.
    pub expires_at: Option<DateTime<Utc>>,
    /// Revocation timestamp.
    pub revoked_at: Option<DateTime<Utc>>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

/// A row of `agent_listings`.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentListingRow {
    /// Listing identifier.
    pub id: AgentListingId,
    /// Tenant owning the source Agent.
    pub tenant_id: TenantId,
    /// Space owning the source Agent.
    pub space_id: SpaceId,
    /// Source Agent identifier.
    pub agent_id: AgentId,
    /// User who last published the listing.
    pub created_by_user_id: Option<UserId>,
    /// Snapshot of the creator display name.
    pub creator_name: String,
    /// Snapshot of the creator website.
    pub creator_website: Option<String>,
    /// Snapshot of the creator's verified domain.
    pub creator_domain: Option<String>,
    /// Whether the creator's domain is verified.
    pub creator_domain_verified: bool,
    /// Snapshot of the Agent name.
    pub name: String,
    /// Snapshot of the Agent role.
    pub role: String,
    /// Snapshot of the public description.
    pub description: String,
    /// Source Agent revision.
    pub version: i32,
    /// Snapshot of the model.
    pub model: String,
    /// Snapshot of enabled tools.
    pub tools: Vec<String>,
    /// Snapshot of enabled skills.
    pub skills: Vec<String>,
    /// Snapshot of explicitly bound MCP server display names.
    pub mcp_servers: Vec<String>,
    /// Snapshot of conversation starters.
    pub conversation_starters: Vec<String>,
    /// Public Action names.
    pub action_names: Vec<String>,
    /// Store category.
    pub category: String,
    /// Searchable tags.
    pub tags: Vec<String>,
    /// Whether the listing is visible in the public catalog.
    pub published: bool,
    /// Number of installations.
    pub install_count: i64,
    /// Number of runs executed through installed copies.
    pub run_count: i64,
    /// First publication timestamp.
    pub published_at: DateTime<Utc>,
    /// Last metadata update timestamp.
    pub updated_at: DateTime<Utc>,
}

/// One daily Agent Store metric row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentListingMetricRow {
    /// UTC day.
    pub day: NaiveDate,
    /// Installations recorded that day.
    pub installs: i64,
    /// Runs of installed copies recorded that day.
    pub runs: i64,
}

pg_row!(AgentListingMetricRow, |row| {
    day: row.try_get("day")?,
    installs: row.try_get("installs")?,
    runs: row.try_get("runs")?,
});

/// A row of `user_files`.
#[derive(Clone, Debug, PartialEq)]
pub struct UserFileRow {
    /// File identifier.
    pub id: UserFileId,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Owning space.
    pub space_id: SpaceId,
    /// User who owns the file.
    pub user_id: UserId,
    /// Original file name.
    pub name: String,
    /// MIME type.
    pub mime: String,
    /// `text`, `image`, `document` or `audio`.
    pub kind: String,
    /// Object size in bytes.
    pub byte_size: i64,
    /// Object-storage key.
    pub object_key: String,
    /// Upload timestamp.
    pub created_at: DateTime<Utc>,
}

pg_row!(UserFileRow, |row| {
    id: UserFileId::new(row.try_get("id")?),
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    user_id: UserId::new(row.try_get("user_id")?),
    name: row.try_get("name")?,
    mime: row.try_get("mime")?,
    kind: row.try_get("kind")?,
    byte_size: row.try_get("byte_size")?,
    object_key: row.try_get("object_key")?,
    created_at: row.try_get("created_at")?,
});

pg_row!(AgentListingRow, |row| {
    id: AgentListingId::new(row.try_get("id")?),
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    agent_id: AgentId::new(row.try_get("agent_id")?),
    created_by_user_id: row
        .try_get::<Option<Uuid>, _>("created_by_user_id")?
        .map(UserId::new),
    creator_name: row.try_get("creator_name")?,
    creator_website: row.try_get("creator_website")?,
    creator_domain: row.try_get("creator_domain")?,
    creator_domain_verified: row.try_get("creator_domain_verified")?,
    name: row.try_get("name")?,
    role: row.try_get("role")?,
    description: row.try_get("description")?,
    version: row.try_get("version")?,
    model: row.try_get("model")?,
    tools: row.try_get("tools")?,
    skills: row.try_get("skills")?,
    mcp_servers: row.try_get("mcp_servers")?,
    conversation_starters: row.try_get("conversation_starters")?,
    action_names: row.try_get("action_names")?,
    category: row.try_get("category")?,
    tags: row.try_get("tags")?,
    published: row.try_get("published")?,
    install_count: row.try_get("install_count")?,
    run_count: row.try_get("run_count")?,
    published_at: row.try_get("published_at")?,
    updated_at: row.try_get("updated_at")?,
});

/// A global public builder profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuilderProfileRow {
    /// Owning user.
    pub user_id: UserId,
    /// Public builder display name.
    pub display_name: String,
    /// Public website URL.
    pub website_url: Option<String>,
    /// Domain verified through DNS TXT.
    pub domain: Option<String>,
    /// Current DNS TXT verification token.
    pub verification_token: Option<String>,
    /// Verification timestamp.
    pub verified_at: Option<DateTime<Utc>>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

pg_row!(BuilderProfileRow, |row| {
    user_id: UserId::new(row.try_get("user_id")?),
    display_name: row.try_get("display_name")?,
    website_url: row.try_get("website_url")?,
    domain: row.try_get("domain")?,
    verification_token: row.try_get("verification_token")?,
    verified_at: row.try_get("verified_at")?,
    updated_at: row.try_get("updated_at")?,
});

/// A verified email domain configured for one workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceDomainRow {
    /// Domain configuration identifier.
    pub id: Uuid,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Workspace joined by matching verified emails.
    pub space_id: SpaceId,
    /// Normalized lowercase domain.
    pub domain: String,
    /// Pending DNS TXT verification token.
    pub verification_token: Option<String>,
    /// Role granted to matching users.
    pub auto_join_role: MembershipRole,
    /// Administrator who configured the domain.
    pub created_by_user_id: Option<UserId>,
    /// Verification timestamp.
    pub verified_at: Option<DateTime<Utc>>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

pg_row!(WorkspaceDomainRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    domain: row.try_get("domain")?,
    verification_token: row.try_get("verification_token")?,
    auto_join_role: {
        use sqlx::Row as _;
        let value: String = row.try_get("auto_join_role")?;
        membership_role_from_db(&value)?
    },
    created_by_user_id: row
        .try_get::<Option<Uuid>, _>("created_by_user_id")?
        .map(UserId::new),
    verified_at: row.try_get("verified_at")?,
    created_at: row.try_get("created_at")?,
    updated_at: row.try_get("updated_at")?,
});

/// A global public account profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublicProfileRow {
    /// Owning user.
    pub user_id: UserId,
    /// Public profile URL slug.
    pub slug: String,
    /// Short public biography.
    pub bio: String,
    /// Whether the profile can be resolved publicly.
    pub is_public: bool,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

pg_row!(PublicProfileRow, |row| {
    user_id: UserId::new(row.try_get("user_id")?),
    slug: row.try_get("slug")?,
    bio: row.try_get("bio")?,
    is_public: row.try_get("is_public")?,
    created_at: row.try_get("created_at")?,
    updated_at: row.try_get("updated_at")?,
});

/// A published Site shown in a public profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublicProfileSiteRow {
    /// Published Site identifier.
    pub site_id: Uuid,
    /// Public Site slug.
    pub slug: String,
    /// Published Site title.
    pub title: String,
    /// Published Site description.
    pub description: String,
    /// Canvas artifact kind.
    pub kind: String,
    /// Canvas artifact language.
    pub language: String,
    /// Last Site update timestamp.
    pub updated_at: DateTime<Utc>,
}

pg_row!(PublicProfileSiteRow, |row| {
    site_id: row.try_get("site_id")?,
    slug: row.try_get("slug")?,
    title: row.try_get("title")?,
    description: row.try_get("description")?,
    kind: row.try_get("kind")?,
    language: row.try_get("language")?,
    updated_at: row.try_get("updated_at")?,
});

pg_row!(AgentShareRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    agent_id: AgentId::new(row.try_get("agent_id")?),
    created_by_user_id: row
        .try_get::<Option<Uuid>, _>("created_by_user_id")?
        .map(UserId::new),
    token_hash: row.try_get("token_hash")?,
    expires_at: row.try_get("expires_at")?,
    revoked_at: row.try_get("revoked_at")?,
    created_at: row.try_get("created_at")?,
});

pg_row!(ProjectShareRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    project_id: ProjectId::new(row.try_get("project_id")?),
    created_by_user_id: row
        .try_get::<Option<Uuid>, _>("created_by_user_id")?
        .map(UserId::new),
    token_hash: row.try_get("token_hash")?,
    expires_at: row.try_get("expires_at")?,
    revoked_at: row.try_get("revoked_at")?,
    created_at: row.try_get("created_at")?,
});

pg_row!(SessionShareRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    session_id: SessionId::new(row.try_get("session_id")?),
    created_by_user_id: row
        .try_get::<Option<Uuid>, _>("created_by_user_id")?
        .map(UserId::new),
    token_hash: row.try_get("token_hash")?,
    expires_at: row.try_get("expires_at")?,
    revoked_at: row.try_get("revoked_at")?,
    created_at: row.try_get("created_at")?,
});

/// Metadata of a row in `generated_media`; the bytes are fetched separately.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeneratedMediaRow {
    /// Media identifier.
    pub id: Uuid,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space that generated the media.
    pub space_id: SpaceId,
    /// Session that generated the media, when known.
    pub session_id: Option<SessionId>,
    /// Run that generated the media, when known.
    pub run_id: Option<RunId>,
    /// `image`, `video` or `audio`.
    pub kind: String,
    /// MIME type of the stored bytes.
    pub mime: String,
    /// Size of the stored bytes.
    pub byte_size: i32,
    /// SHA-256 hash of the public media token.
    pub token_hash: String,
    /// Provider that produced the media, when known.
    pub provider: Option<String>,
    /// Upstream job or clip identifier, when known.
    pub provider_id: Option<String>,
    /// Upstream model identifier, when known.
    pub model: Option<String>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

pg_row!(GeneratedMediaRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    session_id: row
        .try_get::<Option<Uuid>, _>("session_id")?
        .map(SessionId::new),
    run_id: row.try_get::<Option<Uuid>, _>("run_id")?.map(RunId::new),
    kind: row.try_get("kind")?,
    mime: row.try_get("mime")?,
    byte_size: row.try_get("byte_size")?,
    token_hash: row.try_get("token_hash")?,
    provider: row.try_get("provider")?,
    provider_id: row.try_get("provider_id")?,
    model: row.try_get("model")?,
    created_at: row.try_get("created_at")?,
});

/// A row of `message_feedback`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageFeedbackRow {
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space containing the rated message.
    pub space_id: SpaceId,
    /// Rated message.
    pub message_id: MessageId,
    /// User who submitted the rating.
    pub user_id: UserId,
    /// `1` for thumbs up and `-1` for thumbs down.
    pub rating: i16,
    /// Optional free-form reason.
    pub reason: String,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

pg_row!(MessageFeedbackRow, |row| {
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    message_id: MessageId::new(row.try_get("message_id")?),
    user_id: UserId::new(row.try_get("user_id")?),
    rating: row.try_get("rating")?,
    reason: row.try_get("reason")?,
    created_at: row.try_get("created_at")?,
    updated_at: row.try_get("updated_at")?,
});

/// A row of `scheduled_tasks`.
#[derive(Clone, Debug, PartialEq)]
pub struct ScheduledTaskRow {
    /// Task identifier.
    pub id: Uuid,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space containing the task.
    pub space_id: SpaceId,
    /// Optional project inherited by created sessions/runs.
    pub project_id: Option<ProjectId>,
    /// Optional existing session to append runs to.
    pub session_id: Option<SessionId>,
    /// Optional Agent bound to connector-triggered runs.
    pub agent_id: Option<AgentId>,
    /// User who created the task and whose custom instructions apply.
    pub user_id: Option<UserId>,
    /// Human-readable task name.
    pub name: String,
    /// Prompt sent on every execution.
    pub prompt: String,
    /// Optional model override.
    pub model: Option<String>,
    /// Recurrence interval in minutes for interval schedules.
    pub interval_minutes: Option<i32>,
    /// Recurrence kind.
    pub schedule_kind: String,
    /// `task` for scheduled prompts, `connector` for custom data sources.
    pub source_kind: String,
    /// IANA timezone used for wall-clock schedules.
    pub timezone: String,
    /// Local run time for recurring schedules.
    pub run_time: Option<NaiveTime>,
    /// ISO weekdays for weekly schedules.
    pub weekdays: Vec<i16>,
    /// Day of month for monthly schedules.
    pub day_of_month: Option<i16>,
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
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Update timestamp.
    pub updated_at: DateTime<Utc>,
}

pg_row!(ScheduledTaskRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    project_id: row.try_get::<Option<Uuid>, _>("project_id")?.map(ProjectId::new),
    session_id: row
        .try_get::<Option<Uuid>, _>("session_id")?
        .map(SessionId::new),
    agent_id: row.try_get::<Option<Uuid>, _>("agent_id")?.map(AgentId::new),
    user_id: row.try_get::<Option<Uuid>, _>("user_id")?.map(UserId::new),
    name: row.try_get("name")?,
    prompt: row.try_get("prompt")?,
    model: row.try_get("model")?,
    interval_minutes: row.try_get("interval_minutes")?,
    schedule_kind: row.try_get("schedule_kind")?,
    source_kind: row.try_get("source_kind")?,
    timezone: row.try_get("timezone")?,
    run_time: row.try_get("run_time")?,
    weekdays: row.try_get("weekdays")?,
    day_of_month: row.try_get("day_of_month")?,
    run_at: row.try_get("run_at")?,
    enabled: row.try_get("enabled")?,
    last_run_at: row.try_get("last_run_at")?,
    next_run_at: row.try_get("next_run_at")?,
    last_run_id: row.try_get::<Option<Uuid>, _>("last_run_id")?.map(RunId::new),
    created_at: row.try_get("created_at")?,
    updated_at: row.try_get("updated_at")?,
});

/// A row of `task_webhooks`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskWebhookRow {
    /// Webhook identifier.
    pub id: Uuid,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space containing the task.
    pub space_id: SpaceId,
    /// Task triggered by this webhook.
    pub task_id: Uuid,
    /// User who created the webhook, when known.
    pub created_by_user_id: Option<UserId>,
    /// SHA-256 hash of the bearer token.
    pub token_hash: String,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Revocation timestamp.
    pub revoked_at: Option<DateTime<Utc>>,
    /// Most recent successful trigger.
    pub last_triggered_at: Option<DateTime<Utc>>,
}

pg_row!(TaskWebhookRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    task_id: row.try_get("task_id")?,
    created_by_user_id: row
        .try_get::<Option<Uuid>, _>("created_by_user_id")?
        .map(UserId::new),
    token_hash: row.try_get("token_hash")?,
    created_at: row.try_get("created_at")?,
    revoked_at: row.try_get("revoked_at")?,
    last_triggered_at: row.try_get("last_triggered_at")?,
});

/// A row of `task_shares`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskShareRow {
    /// Share identifier.
    pub id: Uuid,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space containing the shared task.
    pub space_id: SpaceId,
    /// Shared task.
    pub task_id: Uuid,
    /// User who created the share, when known.
    pub created_by_user_id: Option<UserId>,
    /// SHA-256 hash of the public token.
    pub token_hash: String,
    /// Optional expiry.
    pub expires_at: Option<DateTime<Utc>>,
    /// Revocation timestamp.
    pub revoked_at: Option<DateTime<Utc>>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

pg_row!(TaskShareRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    task_id: row.try_get("task_id")?,
    created_by_user_id: row
        .try_get::<Option<Uuid>, _>("created_by_user_id")?
        .map(UserId::new),
    token_hash: row.try_get("token_hash")?,
    expires_at: row.try_get("expires_at")?,
    revoked_at: row.try_get("revoked_at")?,
    created_at: row.try_get("created_at")?,
});

/// A row of `sites`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SiteRow {
    /// Site identifier.
    pub id: Uuid,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space containing the source artifact.
    pub space_id: SpaceId,
    /// Source Canvas artifact.
    pub artifact_id: Uuid,
    /// User who published the site.
    pub created_by_user_id: Option<UserId>,
    /// Public URL slug.
    pub slug: String,
    /// Published page title.
    pub title: String,
    /// Published page description.
    pub description: String,
    /// Source artifact kind.
    pub kind: String,
    /// Source artifact language.
    pub language: String,
    /// Source artifact version at publish time.
    pub artifact_version: i32,
    /// Published page content snapshot.
    pub content: String,
    /// Last publish timestamp.
    pub published_at: DateTime<Utc>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

pg_row!(SiteRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    artifact_id: row.try_get("artifact_id")?,
    created_by_user_id: row
        .try_get::<Option<Uuid>, _>("created_by_user_id")?
        .map(UserId::new),
    slug: row.try_get("slug")?,
    title: row.try_get("title")?,
    description: row.try_get("description")?,
    kind: row.try_get("kind")?,
    language: row.try_get("language")?,
    artifact_version: row.try_get("artifact_version")?,
    content: row.try_get("content")?,
    published_at: row.try_get("published_at")?,
    created_at: row.try_get("created_at")?,
    updated_at: row.try_get("updated_at")?,
});

/// A row of `pulse_digests`.
#[derive(Clone, Debug, PartialEq)]
pub struct PulseDigestRow {
    /// Digest identifier.
    pub id: Uuid,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space the digest belongs to.
    pub space_id: SpaceId,
    /// User who owns the digest.
    pub user_id: UserId,
    /// Digest title.
    pub title: String,
    /// Short summary.
    pub summary: String,
    /// Structured digest items.
    pub items: Value,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// When the user marked it read.
    pub read_at: Option<DateTime<Utc>>,
}

pg_row!(PulseDigestRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    user_id: UserId::new(row.try_get("user_id")?),
    title: row.try_get("title")?,
    summary: row.try_get("summary")?,
    items: row.try_get("items")?,
    created_at: row.try_get("created_at")?,
    read_at: row.try_get("read_at")?,
});

/// A row of `notifications`.
#[derive(Clone, Debug, PartialEq)]
pub struct NotificationRow {
    /// Notification identifier.
    pub id: Uuid,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space the notification belongs to.
    pub space_id: SpaceId,
    /// Recipient user.
    pub user_id: UserId,
    /// Notification kind (`group_message`, `task`, ...).
    pub kind: String,
    /// Short title.
    pub title: String,
    /// Body text.
    pub body: String,
    /// Optional client link (`session:<id>`).
    pub link: Option<String>,
    /// When marked read.
    pub read_at: Option<DateTime<Utc>>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

pg_row!(NotificationRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    user_id: UserId::new(row.try_get("user_id")?),
    kind: row.try_get("kind")?,
    title: row.try_get("title")?,
    body: row.try_get("body")?,
    link: row.try_get("link")?,
    read_at: row.try_get("read_at")?,
    created_at: row.try_get("created_at")?,
});

/// A row of `artifacts`.
#[derive(Clone, Debug, PartialEq)]
pub struct ArtifactRow {
    /// Artifact identifier.
    pub id: Uuid,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space containing the artifact.
    pub space_id: SpaceId,
    /// Session containing the artifact.
    pub session_id: SessionId,
    /// Run that created or updated the artifact, when known.
    pub run_id: Option<RunId>,
    /// Source message, when saved from chat.
    pub message_id: Option<MessageId>,
    /// User who created the artifact.
    pub user_id: Option<UserId>,
    /// Display title.
    pub title: String,
    /// `document` or `code`.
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

pg_row!(ArtifactRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    session_id: SessionId::new(row.try_get("session_id")?),
    run_id: row.try_get::<Option<Uuid>, _>("run_id")?.map(RunId::new),
    message_id: row
        .try_get::<Option<Uuid>, _>("message_id")?
        .map(MessageId::new),
    user_id: row.try_get::<Option<Uuid>, _>("user_id")?.map(UserId::new),
    title: row.try_get("title")?,
    kind: row.try_get("kind")?,
    language: row.try_get("language")?,
    content: row.try_get("content")?,
    version: row.try_get("version")?,
    created_at: row.try_get("created_at")?,
    updated_at: row.try_get("updated_at")?,
});

/// A row of `artifact_comments`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtifactCommentRow {
    /// Comment identifier.
    pub id: Uuid,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space containing the artifact.
    pub space_id: SpaceId,
    /// Artifact being discussed.
    pub artifact_id: Uuid,
    /// Comment author.
    pub user_id: UserId,
    /// Comment body.
    pub body: String,
    /// Resolution timestamp, when resolved.
    pub resolved_at: Option<DateTime<Utc>>,
    /// User who resolved the comment.
    pub resolved_by_user_id: Option<UserId>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

pg_row!(ArtifactCommentRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    artifact_id: row.try_get("artifact_id")?,
    user_id: UserId::new(row.try_get("user_id")?),
    body: row.try_get("body")?,
    resolved_at: row.try_get("resolved_at")?,
    resolved_by_user_id: row
        .try_get::<Option<Uuid>, _>("resolved_by_user_id")?
        .map(UserId::new),
    created_at: row.try_get("created_at")?,
    updated_at: row.try_get("updated_at")?,
});

/// A row of `artifact_versions`: one persisted revision of an artifact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtifactVersionRow {
    /// Artifact the revision belongs to.
    pub artifact_id: Uuid,
    /// Monotonic version number.
    pub version: i32,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space containing the artifact.
    pub space_id: SpaceId,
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

/// One short-lived bearer ticket for downloading a Canvas artifact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtifactExportTokenRow {
    /// Ticket identifier.
    pub id: Uuid,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space containing the artifact.
    pub space_id: SpaceId,
    /// Artifact being exported.
    pub artifact_id: Uuid,
    /// User who requested the download.
    pub created_by_user_id: Option<UserId>,
    /// SHA-256 hex digest of the bearer token.
    pub token_hash: String,
    /// `original` or `json`.
    pub format: String,
    /// Ticket expiration.
    pub expires_at: DateTime<Utc>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

pg_row!(ArtifactExportTokenRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    artifact_id: row.try_get("artifact_id")?,
    created_by_user_id: row
        .try_get::<Option<Uuid>, _>("created_by_user_id")?
        .map(UserId::new),
    token_hash: row.try_get("token_hash")?,
    format: row.try_get("export_format")?,
    expires_at: row.try_get("expires_at")?,
    created_at: row.try_get("created_at")?,
});

/// A row of `artifact_shares`.
#[derive(Clone, Debug, PartialEq)]
pub struct ArtifactShareRow {
    /// Share identifier.
    pub id: Uuid,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space containing the shared artifact.
    pub space_id: SpaceId,
    /// Shared artifact.
    pub artifact_id: Uuid,
    /// User who created the share, when known.
    pub created_by_user_id: Option<UserId>,
    /// SHA-256 hash of the public token.
    pub token_hash: String,
    /// Optional expiry.
    pub expires_at: Option<DateTime<Utc>>,
    /// Revocation timestamp.
    pub revoked_at: Option<DateTime<Utc>>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

/// A one-time SAML authorization code bound to a provisioned identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SamlAuthCodeRow {
    /// Tenant selected for the login.
    pub tenant_id: TenantId,
    /// Local user bound to the SAML identity.
    pub user_id: UserId,
    /// Stable identity issuer (`saml:<idp entity id>`).
    pub issuer: String,
    /// SAML NameID subject.
    pub subject: String,
    /// Verified email address.
    pub email: String,
    /// Display name.
    pub display_name: String,
    /// Client callback URL.
    pub redirect_uri: String,
    /// Opaque client-side state value.
    pub client_state: String,
    /// Code expiration.
    pub expires_at: DateTime<Utc>,
    /// Consumption timestamp, once exchanged.
    pub consumed_at: Option<DateTime<Utc>>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

/// A pending SP-initiated SAML login request resolved by RelayState.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SamlAuthRequestRow {
    /// Opaque RelayState value.
    pub relay_state: String,
    /// SAML AuthnRequest id expected in the response.
    pub request_id: String,
    /// Client callback URL.
    pub redirect_uri: String,
    /// Opaque client-side state.
    pub client_state: String,
    /// Request expiration.
    pub expires_at: DateTime<Utc>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

pg_row!(SamlAuthRequestRow, |row| {
    relay_state: row.try_get("relay_state")?,
    request_id: row.try_get("request_id")?,
    redirect_uri: row.try_get("redirect_uri")?,
    client_state: row.try_get("client_state")?,
    expires_at: row.try_get("expires_at")?,
    created_at: row.try_get("created_at")?,
});

pg_row!(SamlAuthCodeRow, |row| {
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    user_id: UserId::new(row.try_get("user_id")?),
    issuer: row.try_get("issuer")?,
    subject: row.try_get("subject")?,
    email: row.try_get("email")?,
    display_name: row.try_get("display_name")?,
    redirect_uri: row.try_get("redirect_uri")?,
    client_state: row.try_get("client_state")?,
    expires_at: row.try_get("expires_at")?,
    consumed_at: row.try_get("consumed_at")?,
    created_at: row.try_get("created_at")?,
});

pg_row!(ArtifactVersionRow, |row| {
    artifact_id: row.try_get("artifact_id")?,
    version: row.try_get("version")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    title: row.try_get("title")?,
    language: row.try_get("language")?,
    content: row.try_get("content")?,
    created_by_user_id: row
        .try_get::<Option<Uuid>, _>("created_by_user_id")?
        .map(UserId::new),
    created_at: row.try_get("created_at")?,
});

pg_row!(ArtifactShareRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    artifact_id: row.try_get("artifact_id")?,
    created_by_user_id: row
        .try_get::<Option<Uuid>, _>("created_by_user_id")?
        .map(UserId::new),
    token_hash: row.try_get("token_hash")?,
    expires_at: row.try_get("expires_at")?,
    revoked_at: row.try_get("revoked_at")?,
    created_at: row.try_get("created_at")?,
});

/// A row of `projects`.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectRow {
    /// Project identifier.
    pub id: ProjectId,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space the project lives in.
    pub space_id: SpaceId,
    /// Human readable name.
    pub name: String,
    /// System instructions applied to sessions of the project.
    pub instructions: String,
    /// Default model for runs started in the project, when one is chosen.
    pub default_model: Option<String>,
    /// Optional shared repository URL associated with the project.
    pub repository_url: Option<String>,
    /// `space` or `private`.
    pub visibility: String,
    /// User who created the project, when known.
    pub created_by_user_id: Option<UserId>,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
}

/// A project collaborator joined with display fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectMemberRow {
    /// User identifier.
    pub user_id: UserId,
    /// Email address.
    pub email: String,
    /// Display name.
    pub display_name: String,
    /// `owner`, `editor` or `viewer`.
    pub role: String,
    /// Membership creation time.
    pub created_at: DateTime<Utc>,
}

/// A row of `prompt_templates`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptTemplateRow {
    /// Prompt identifier.
    pub id: Uuid,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space the prompt belongs to.
    pub space_id: SpaceId,
    /// User who owns the prompt.
    pub user_id: UserId,
    /// Short title.
    pub title: String,
    /// Prompt body inserted into the composer.
    pub body: String,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Update timestamp.
    pub updated_at: DateTime<Utc>,
}

pg_row!(PromptTemplateRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    user_id: UserId::new(row.try_get("user_id")?),
    title: row.try_get("title")?,
    body: row.try_get("body")?,
    created_at: row.try_get("created_at")?,
    updated_at: row.try_get("updated_at")?,
});

pg_row!(ProjectRow, |row| {
    id: ProjectId::new(row.try_get("id")?),
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    name: row.try_get("name")?,
    instructions: row.try_get("instructions")?,
    default_model: row.try_get("default_model")?,
    repository_url: row.try_get("repository_url")?,
    visibility: row.try_get("visibility")?,
    created_by_user_id: row
        .try_get::<Option<Uuid>, _>("created_by_user_id")?
        .map(UserId::new),
    created_at: row.try_get("created_at")?,
});

pg_row!(ProjectMemberRow, |row| {
    user_id: UserId::new(row.try_get("user_id")?),
    email: row.try_get("email")?,
    display_name: row.try_get("display_name")?,
    role: row.try_get("role")?,
    created_at: row.try_get("created_at")?,
});

/// A row of `usage_records`.
#[derive(Clone, Debug, PartialEq)]
pub struct UsageRecordRow {
    /// Storage identifier of the record.
    pub id: Uuid,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space the run belonged to.
    pub space_id: SpaceId,
    /// Session the run belonged to.
    pub session_id: SessionId,
    /// Run the usage was accounted for.
    pub run_id: RunId,
    /// Provider adapter that served the run.
    pub provider: String,
    /// Model the run executed against.
    pub model: String,
    /// Prompt tokens consumed.
    pub input_tokens: i64,
    /// Completion tokens produced.
    pub output_tokens: i64,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
}

pg_row!(UsageRecordRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    session_id: SessionId::new(row.try_get("session_id")?),
    run_id: RunId::new(row.try_get("run_id")?),
    provider: row.try_get("provider")?,
    model: row.try_get("model")?,
    input_tokens: row.try_get("input_tokens")?,
    output_tokens: row.try_get("output_tokens")?,
    created_at: row.try_get("created_at")?,
});

/// A row of `provider_credentials`, **without** the ciphertext and nonce.
///
/// `list_redacted` and `insert` only ever select these columns, so the secret
/// material cannot leak through the metadata path by accident. The ciphertext
/// is fetched explicitly, one row at a time, with
/// [`credentials::get_ciphertext`](crate::credentials::get_ciphertext).
#[derive(Clone, Debug, PartialEq)]
pub struct CredentialRow {
    /// Credential identifier.
    pub id: Uuid,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space the credential belongs to.
    pub space_id: SpaceId,
    /// Provider the credential is for, e.g. `openai`.
    pub provider: String,
    /// Upstream API endpoint used with this credential.
    pub base_url: String,
    /// Human readable label chosen by the user.
    pub label: String,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
    /// When the credential was revoked, if it was.
    pub revoked_at: Option<DateTime<Utc>>,
}

pg_row!(CredentialRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    provider: row.try_get("provider")?,
    base_url: row.try_get("base_url")?,
    label: row.try_get("label")?,
    created_at: row.try_get("created_at")?,
    revoked_at: row.try_get("revoked_at")?,
});

/// A row of `computers`.
#[derive(Clone, Debug, PartialEq)]
pub struct ComputerRow {
    /// Computer identifier.
    pub id: ComputerId,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space the computer lives in.
    pub space_id: SpaceId,
    /// User that owns the computer.
    pub owner_user_id: UserId,
    /// Human readable name.
    pub name: String,
    /// Container image the computer runs.
    pub image: String,
    /// Lifecycle state.
    pub state: ComputerState,
    /// CPU limit in whole cores.
    pub cpu_limit: i32,
    /// Memory limit in MiB.
    pub memory_mb: i32,
    /// Key of the persistent workspace volume.
    pub volume_key: String,
    /// Lease deadline, when the computer expires on its own.
    pub expires_at: Option<DateTime<Utc>>,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
    /// Last modification timestamp (UTC).
    pub updated_at: DateTime<Utc>,
}

pg_row!(ComputerRow, |row| {
    id: ComputerId::new(row.try_get("id")?),
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    owner_user_id: UserId::new(row.try_get("owner_user_id")?),
    name: row.try_get("name")?,
    image: row.try_get("image")?,
    state: computer_state_from_db(row.try_get("state")?)?,
    cpu_limit: row.try_get("cpu_limit")?,
    memory_mb: row.try_get("memory_mb")?,
    volume_key: row.try_get("volume_key")?,
    expires_at: row.try_get("expires_at")?,
    created_at: row.try_get("created_at")?,
    updated_at: row.try_get("updated_at")?,
});

/// A row of `tool_approvals`.
#[derive(Clone, Debug, PartialEq)]
pub struct ApprovalRow {
    /// Approval identifier.
    pub id: ApprovalId,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space of the run.
    pub space_id: SpaceId,
    /// Run that requested the call.
    pub run_id: RunId,
    /// Tool call identifier.
    pub tool_call_id: String,
    /// Tool name.
    pub tool_name: String,
    /// Tool arguments.
    pub args: Value,
    /// Decision state.
    pub status: ApprovalStatus,
    /// User that decided.
    pub decided_by: Option<UserId>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Decision timestamp.
    pub decided_at: Option<DateTime<Utc>>,
}

pg_row!(ApprovalRow, |row| {
    id: ApprovalId::new(row.try_get("id")?),
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    run_id: RunId::new(row.try_get("run_id")?),
    tool_call_id: row.try_get("tool_call_id")?,
    tool_name: row.try_get("tool_name")?,
    args: row.try_get("args")?,
    status: approval_status_from_db(row.try_get("status")?)?,
    decided_by: row.try_get::<Option<Uuid>, _>("decided_by")?.map(UserId::new),
    created_at: row.try_get("created_at")?,
    decided_at: row.try_get("decided_at")?,
});

/// A row of `memories`.
#[derive(Clone, Debug, PartialEq)]
pub struct MemoryRow {
    /// Memory identifier.
    pub id: MemoryId,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space of the memory.
    pub space_id: SpaceId,
    /// Project scope, when any.
    pub project_id: Option<ProjectId>,
    /// User scope, when any.
    pub user_id: Option<UserId>,
    /// Scope.
    pub scope: MemoryScope,
    /// Memory text.
    pub content: String,
    /// Pinned memories are always recalled first.
    pub pinned: bool,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
    /// Conversation that produced this memory, when known.
    pub source_session_id: Option<SessionId>,
    /// Message that produced this memory, when known.
    pub source_message_id: Option<MessageId>,
}

pg_row!(MemoryRow, |row| {
    id: MemoryId::new(row.try_get("id")?),
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    project_id: row.try_get::<Option<Uuid>, _>("project_id")?.map(ProjectId::new),
    user_id: row.try_get::<Option<Uuid>, _>("user_id")?.map(UserId::new),
    scope: MemoryScope::from_db(row.try_get("scope")?)
        .ok_or_else(|| decode_error("memories.scope", "unknown"))?,
    content: row.try_get("content")?,
    pinned: row.try_get("pinned")?,
    created_at: row.try_get("created_at")?,
    updated_at: row.try_get("updated_at")?,
    source_session_id: row
        .try_get::<Option<Uuid>, _>("source_session_id")?
        .map(SessionId::new),
    source_message_id: row
        .try_get::<Option<Uuid>, _>("source_message_id")?
        .map(MessageId::new),
});

/// A row of `agents`.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentRow {
    /// Agent identifier.
    pub id: AgentId,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space of the agent.
    pub space_id: SpaceId,
    /// Short role label shown in Agent pickers and cards.
    pub role: String,
    /// Unique display name inside the space.
    pub name: String,
    /// Public-facing description shown in pickers and shared profiles.
    pub description: String,
    /// System prompt.
    pub system_prompt: String,
    /// Model used for child runs.
    pub model: String,
    /// Allowed tools.
    pub tools: Vec<String>,
    /// Allowed skills.
    pub skills: Vec<String>,
    /// MCP servers explicitly bound to this Agent. Empty inherits all.
    pub mcp_server_ids: Vec<Uuid>,
    /// Default budget JSON.
    pub budget: Value,
    /// Suggested prompts shown before the first message.
    pub conversation_starters: Vec<String>,
    /// Knowledge collections this agent may search.
    pub knowledge_collection_ids: Vec<Uuid>,
    /// Sealed HTTP Action definitions.
    pub actions: Value,
    /// Current immutable revision number.
    pub version: i32,
    /// Whether the agent can be spawned.
    pub enabled: bool,
    /// `private` or `team`.
    pub visibility: String,
    /// User who created the Agent, when known.
    pub created_by_user_id: Option<UserId>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Update timestamp.
    pub updated_at: DateTime<Utc>,
}

pg_row!(AgentRow, |row| {
    id: AgentId::new(row.try_get("id")?),
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    role: row.try_get("role")?,
    name: row.try_get("name")?,
    description: row.try_get("description")?,
    system_prompt: row.try_get("system_prompt")?,
    model: row.try_get("model")?,
    tools: row.try_get("tools")?,
    skills: row.try_get("skills")?,
    mcp_server_ids: row.try_get("mcp_server_ids")?,
    budget: row.try_get("budget")?,
    conversation_starters: row.try_get("conversation_starters")?,
    knowledge_collection_ids: row.try_get("knowledge_collection_ids")?,
    actions: row.try_get("actions")?,
    version: row.try_get("version")?,
    enabled: row.try_get("enabled")?,
    visibility: row.try_get("visibility")?,
    created_by_user_id: row
        .try_get::<Option<Uuid>, _>("created_by_user_id")?
        .map(UserId::new),
    created_at: row.try_get("created_at")?,
    updated_at: row.try_get("updated_at")?,
});

/// An immutable revision of an agent definition.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentVersionRow {
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space containing the agent.
    pub space_id: SpaceId,
    /// Agent the revision belongs to.
    pub agent_id: AgentId,
    /// Monotonic revision number.
    pub version: i32,
    /// Agent name at this revision.
    pub name: String,
    /// Short role label at this revision.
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
    /// MCP servers explicitly bound at this revision.
    pub mcp_server_ids: Vec<Uuid>,
    /// Budget JSON at this revision.
    pub budget: Value,
    /// Conversation starters at this revision.
    pub conversation_starters: Vec<String>,
    /// Attached knowledge collection ids at this revision.
    pub knowledge_collection_ids: Vec<Uuid>,
    /// Sealed HTTP Action definitions at this revision.
    pub actions: Value,
    /// `private` or `team` at this revision.
    pub visibility: String,
    /// User who produced the revision, when known.
    pub created_by_user_id: Option<UserId>,
    /// Revision timestamp.
    pub created_at: DateTime<Utc>,
}

pg_row!(AgentVersionRow, |row| {
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    agent_id: AgentId::new(row.try_get("agent_id")?),
    version: row.try_get("version")?,
    name: row.try_get("name")?,
    role: row.try_get("role")?,
    description: row.try_get("description")?,
    system_prompt: row.try_get("system_prompt")?,
    model: row.try_get("model")?,
    tools: row.try_get("tools")?,
    skills: row.try_get("skills")?,
    mcp_server_ids: row.try_get("mcp_server_ids")?,
    budget: row.try_get("budget")?,
    conversation_starters: row.try_get("conversation_starters")?,
    knowledge_collection_ids: row.try_get("knowledge_collection_ids")?,
    actions: row.try_get("actions")?,
    visibility: row.try_get("visibility")?,
    created_by_user_id: row
        .try_get::<Option<Uuid>, _>("created_by_user_id")?
        .map(UserId::new),
    created_at: row.try_get("created_at")?,
});

/// A row of `mcp_servers`. The bearer ciphertext is intentionally absent;
/// only the worker's explicit secret query reads those columns.
#[derive(Clone, Debug, PartialEq)]
pub struct McpServerRow {
    /// MCP server identifier.
    pub id: McpServerId,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space of the registration.
    pub space_id: SpaceId,
    /// Unique display name inside the space.
    pub name: String,
    /// `http` or `stdio`.
    pub transport: String,
    /// Streamable HTTP endpoint.
    pub endpoint: Option<String>,
    /// Stdio command.
    pub command: Option<String>,
    /// Stdio arguments.
    pub args: Value,
    /// Whether a sealed bearer token is configured.
    pub has_bearer: bool,
    /// OAuth client and authorization-server metadata (JSON object).
    pub oauth: Value,
    /// Tool allowlist; empty allows every tool.
    pub allowed_tools: Vec<String>,
    /// `auto`, `ask` or `deny`.
    pub approval_policy: String,
    /// Enabled flag.
    pub enabled: bool,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

pg_row!(McpServerRow, |row| {
    id: McpServerId::new(row.try_get("id")?),
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    name: row.try_get("name")?,
    transport: row.try_get("transport")?,
    endpoint: row.try_get("endpoint")?,
    command: row.try_get("command")?,
    args: row.try_get("args")?,
    has_bearer: row.try_get("has_bearer")?,
    oauth: row.try_get("oauth")?,
    allowed_tools: row.try_get("allowed_tools")?,
    approval_policy: row.try_get("approval_policy")?,
    enabled: row.try_get("enabled")?,
    created_at: row.try_get("created_at")?,
    updated_at: row.try_get("updated_at")?,
});

/// A row of `skills`.
#[derive(Clone, Debug, PartialEq)]
pub struct SkillRow {
    /// Skill identifier.
    pub id: SkillId,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space of the skill.
    pub space_id: SpaceId,
    /// Stable skill name.
    pub name: String,
    /// Catalog description.
    pub description: String,
    /// Optional version.
    pub version: String,
    /// Full SKILL.md body.
    pub body: String,
    /// Script files relative to the skill root.
    pub scripts: Vec<String>,
    /// Asset files relative to the skill root.
    pub assets: Vec<String>,
    /// Repository the skill was imported from.
    pub source_url: Option<String>,
    /// Enabled flag.
    pub enabled: bool,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

pg_row!(SkillRow, |row| {
    id: SkillId::new(row.try_get("id")?),
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    name: row.try_get("name")?,
    description: row.try_get("description")?,
    version: row.try_get("version")?,
    body: row.try_get("body")?,
    scripts: row.try_get("scripts")?,
    assets: row.try_get("assets")?,
    source_url: row.try_get("source_url")?,
    enabled: row.try_get("enabled")?,
    created_at: row.try_get("created_at")?,
    updated_at: row.try_get("updated_at")?,
});

/// Space-level model allowlist.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpaceSettingsRow {
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space the settings belong to.
    pub space_id: SpaceId,
    /// Allowed model keys; empty means every advertised model is allowed.
    pub allowed_models: Vec<String>,
    /// Allowed client CIDRs; empty means no network restriction.
    pub allowed_ip_cidrs: Vec<String>,
    /// Whether members may browse and install from the Agent Store.
    pub agent_store_browsing_enabled: bool,
    /// Whether members may publish Agents to the Agent Store.
    pub agent_store_publishing_enabled: bool,
    /// Workspace fallback model when no run, Agent or project overrides it.
    pub default_model: Option<String>,
    /// Exact workspace embedding model reference.
    pub embedding_model: Option<String>,
    /// Exact workspace speech synthesis model reference.
    pub speech_model: Option<String>,
    /// Exact workspace audio transcription model reference.
    pub transcription_model: Option<String>,
    /// Instructions applied to every run in the workspace.
    pub workspace_instructions: String,
    /// Conversation retention in days; `None` keeps conversations forever.
    pub retention_days: Option<i32>,
    /// Daily run limit for this space; `None` inherits the deployment limit.
    pub run_quota_per_day: Option<i32>,
    /// Daily run limit for each member; `None` leaves members unlimited.
    pub member_run_quota_per_day: Option<i32>,
    /// Whether workspace data is protected from deletion and retention.
    pub legal_hold_enabled: bool,
    /// Human-readable reason for the active or most recent legal hold.
    pub legal_hold_reason: String,
    /// When the legal hold was last changed.
    pub legal_hold_updated_at: Option<DateTime<Utc>>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

pg_row!(SpaceSettingsRow, |row| {
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    allowed_models: row.try_get("allowed_models")?,
    allowed_ip_cidrs: row.try_get("allowed_ip_cidrs")?,
    agent_store_browsing_enabled: row.try_get("agent_store_browsing_enabled")?,
    agent_store_publishing_enabled: row.try_get("agent_store_publishing_enabled")?,
    default_model: row.try_get("default_model")?,
    embedding_model: row.try_get("embedding_model")?,
    speech_model: row.try_get("speech_model")?,
    transcription_model: row.try_get("transcription_model")?,
    workspace_instructions: row.try_get("workspace_instructions")?,
    retention_days: row.try_get("retention_days")?,
    run_quota_per_day: row.try_get("run_quota_per_day")?,
    member_run_quota_per_day: row.try_get("member_run_quota_per_day")?,
    legal_hold_enabled: row.try_get("legal_hold_enabled")?,
    legal_hold_reason: row.try_get("legal_hold_reason")?,
    legal_hold_updated_at: row.try_get("legal_hold_updated_at")?,
    updated_at: row.try_get("updated_at")?,
});

/// Rolling summary of a long session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionSummaryRow {
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space of the session.
    pub space_id: SpaceId,
    /// Session being summarized.
    pub session_id: SessionId,
    /// Compact summary of earlier turns.
    pub summary: String,
    /// Number of messages already folded into the summary.
    pub covered_messages: i32,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

pg_row!(SessionSummaryRow, |row| {
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    session_id: SessionId::new(row.try_get("session_id")?),
    summary: row.try_get("summary")?,
    covered_messages: row.try_get("covered_messages")?,
    updated_at: row.try_get("updated_at")?,
});

/// A row of `messages`.
#[derive(Clone, Debug, PartialEq)]
pub struct MessageRow {
    /// Message identifier.
    pub id: MessageId,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space the message lives in.
    pub space_id: SpaceId,
    /// Session the message belongs to.
    pub session_id: SessionId,
    /// Author role.
    pub role: Role,
    /// Ordered content parts.
    pub parts: Vec<Part>,
    /// Run that produced the message, when applicable.
    pub run_id: Option<RunId>,
    /// User who authored the message, when known.
    pub created_by_user_id: Option<UserId>,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
}

pg_row!(MessageRow, |row| {
    id: MessageId::new(row.try_get("id")?),
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    session_id: SessionId::new(row.try_get("session_id")?),
    role: role_from_db(row.try_get("role")?)?,
    parts: row.try_get::<Json<Vec<Part>>, _>("parts")?.0,
    run_id: row.try_get::<Option<Uuid>, _>("run_id")?.map(RunId::new),
    created_by_user_id: row
        .try_get::<Option<Uuid>, _>("created_by_user_id")?
        .map(UserId::new),
    created_at: row.try_get("created_at")?,
});

/// A row of `runs`.
#[derive(Clone, Debug, PartialEq)]
pub struct RunRow {
    /// Run identifier.
    pub id: RunId,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space the run lives in.
    pub space_id: SpaceId,
    /// Session the run belongs to.
    pub session_id: SessionId,
    /// Parent run, for sub-runs.
    pub parent_run_id: Option<RunId>,
    /// Agent definition this run executes, when spawned as a teammate.
    pub agent_id: Option<AgentId>,
    /// User on whose behalf the run executes.
    pub created_by_user_id: Option<UserId>,
    /// Goal this run advances, when the run belongs to goal mode.
    pub goal_id: Option<Uuid>,
    /// Concrete goal step this run advances.
    pub goal_step_id: Option<Uuid>,
    /// Lifecycle state.
    pub status: RunStatus,
    /// Model identifier the run executes against.
    pub model: String,
    /// Budget limits as JSON.
    pub budget: Value,
    /// Token usage accounting as JSON.
    pub usage: Value,
    /// Failure details as JSON, when the run failed.
    pub error: Option<Value>,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
    /// When the run started executing.
    pub started_at: Option<DateTime<Utc>>,
    /// When the run reached a terminal status.
    pub finished_at: Option<DateTime<Utc>>,
}

pg_row!(RunRow, |row| {
    id: RunId::new(row.try_get("id")?),
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    session_id: SessionId::new(row.try_get("session_id")?),
    parent_run_id: row.try_get::<Option<Uuid>, _>("parent_run_id")?.map(RunId::new),
    agent_id: row.try_get::<Option<Uuid>, _>("agent_id")?.map(AgentId::new),
    created_by_user_id: row
        .try_get::<Option<Uuid>, _>("created_by_user_id")?
        .map(UserId::new),
    goal_id: row.try_get("goal_id")?,
    goal_step_id: row.try_get("goal_step_id")?,
    status: run_status_from_db(row.try_get("status")?)?,
    model: row.try_get("model")?,
    budget: row.try_get("budget")?,
    usage: row.try_get("usage")?,
    error: row.try_get("error")?,
    created_at: row.try_get("created_at")?,
    started_at: row.try_get("started_at")?,
    finished_at: row.try_get("finished_at")?,
});

/// A row of `plans`.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanRow {
    pub id: Uuid,
    pub tenant_id: TenantId,
    pub space_id: SpaceId,
    pub session_id: SessionId,
    pub source_run_id: Option<RunId>,
    pub created_by_user_id: Option<UserId>,
    pub title: String,
    pub objective: String,
    pub assumptions: Value,
    pub status: String,
    pub version: i32,
    pub confirmed_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

pg_row!(PlanRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    session_id: SessionId::new(row.try_get("session_id")?),
    source_run_id: row.try_get::<Option<Uuid>, _>("source_run_id")?.map(RunId::new),
    created_by_user_id: row
        .try_get::<Option<Uuid>, _>("created_by_user_id")?
        .map(UserId::new),
    title: row.try_get("title")?,
    objective: row.try_get("objective")?,
    assumptions: row.try_get("assumptions")?,
    status: row.try_get("status")?,
    version: row.try_get("version")?,
    confirmed_at: row.try_get("confirmed_at")?,
    created_at: row.try_get("created_at")?,
    updated_at: row.try_get("updated_at")?,
});

/// A row of `plan_steps`.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanStepRow {
    pub id: Uuid,
    pub tenant_id: TenantId,
    pub space_id: SpaceId,
    pub plan_id: Uuid,
    pub position: i32,
    pub title: String,
    pub detail: String,
    pub completion_criteria: String,
    pub checkpoint: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

pg_row!(PlanStepRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    plan_id: row.try_get("plan_id")?,
    position: row.try_get("position")?,
    title: row.try_get("title")?,
    detail: row.try_get("detail")?,
    completion_criteria: row.try_get("completion_criteria")?,
    checkpoint: row.try_get("checkpoint")?,
    created_at: row.try_get("created_at")?,
    updated_at: row.try_get("updated_at")?,
});

/// A row of `goals`.
#[derive(Clone, Debug, PartialEq)]
pub struct GoalRow {
    pub id: Uuid,
    pub tenant_id: TenantId,
    pub space_id: SpaceId,
    pub session_id: SessionId,
    pub source_plan_id: Option<Uuid>,
    pub created_by_user_id: Option<UserId>,
    pub acting_user_id: Option<UserId>,
    pub agent_id: Option<AgentId>,
    pub title: String,
    pub objective: String,
    pub completion_criteria: String,
    pub status: String,
    pub pause_reason: Option<String>,
    pub model: String,
    pub budget: Value,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

pg_row!(GoalRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    session_id: SessionId::new(row.try_get("session_id")?),
    source_plan_id: row.try_get("source_plan_id")?,
    created_by_user_id: row
        .try_get::<Option<Uuid>, _>("created_by_user_id")?
        .map(UserId::new),
    acting_user_id: row
        .try_get::<Option<Uuid>, _>("acting_user_id")?
        .map(UserId::new),
    agent_id: row.try_get::<Option<Uuid>, _>("agent_id")?.map(AgentId::new),
    title: row.try_get("title")?,
    objective: row.try_get("objective")?,
    completion_criteria: row.try_get("completion_criteria")?,
    status: row.try_get("status")?,
    pause_reason: row.try_get("pause_reason")?,
    model: row.try_get("model")?,
    budget: row.try_get("budget")?,
    started_at: row.try_get("started_at")?,
    finished_at: row.try_get("finished_at")?,
    created_at: row.try_get("created_at")?,
    updated_at: row.try_get("updated_at")?,
});

/// A row of `goal_steps`.
#[derive(Clone, Debug, PartialEq)]
pub struct GoalStepRow {
    pub id: Uuid,
    pub tenant_id: TenantId,
    pub space_id: SpaceId,
    pub goal_id: Uuid,
    pub position: i32,
    pub title: String,
    pub detail: String,
    pub completion_criteria: String,
    pub checkpoint: bool,
    pub status: String,
    pub evidence: Value,
    pub started_at: Option<DateTime<Utc>>,
    pub completed_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

pg_row!(GoalStepRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    goal_id: row.try_get("goal_id")?,
    position: row.try_get("position")?,
    title: row.try_get("title")?,
    detail: row.try_get("detail")?,
    completion_criteria: row.try_get("completion_criteria")?,
    checkpoint: row.try_get("checkpoint")?,
    status: row.try_get("status")?,
    evidence: row.try_get("evidence")?,
    started_at: row.try_get("started_at")?,
    completed_at: row.try_get("completed_at")?,
    created_at: row.try_get("created_at")?,
    updated_at: row.try_get("updated_at")?,
});

/// A row of `goal_events`.
#[derive(Clone, Debug, PartialEq)]
pub struct GoalEventRow {
    pub id: i64,
    pub tenant_id: TenantId,
    pub space_id: SpaceId,
    pub goal_id: Uuid,
    pub actor_user_id: Option<UserId>,
    pub kind: String,
    pub payload: Value,
    pub created_at: DateTime<Utc>,
}

pg_row!(GoalEventRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    goal_id: row.try_get("goal_id")?,
    actor_user_id: row
        .try_get::<Option<Uuid>, _>("actor_user_id")?
        .map(UserId::new),
    kind: row.try_get("kind")?,
    payload: row.try_get("payload")?,
    created_at: row.try_get("created_at")?,
});

/// A row of `run_steps`.
#[derive(Clone, Debug, PartialEq)]
pub struct StepRow {
    /// Step identifier.
    pub id: StepId,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Run the step belongs to.
    pub run_id: RunId,
    /// Zero based position inside the run, part of the idempotency key.
    pub step_index: i32,
    /// Step kind, e.g. `model_call` or `tool_call`.
    pub kind: String,
    /// Step input as JSON.
    pub input: Option<Value>,
    /// Step output as JSON.
    pub output: Option<Value>,
    /// Lifecycle state.
    pub status: StepStatus,
    /// How many times the step has been attempted.
    pub attempt: i32,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
}

pg_row!(StepRow, |row| {
    id: StepId::new(row.try_get("id")?),
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    run_id: RunId::new(row.try_get("run_id")?),
    step_index: row.try_get("step_index")?,
    kind: row.try_get("kind")?,
    input: row.try_get("input")?,
    output: row.try_get("output")?,
    status: StepStatus::from_db(row.try_get("status")?)?,
    attempt: row.try_get("attempt")?,
    created_at: row.try_get("created_at")?,
});

/// A row of `run_events`.
#[derive(Clone, Debug, PartialEq)]
pub struct EventRow {
    /// Storage identifier of the event.
    pub id: i64,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Run the event belongs to.
    pub run_id: RunId,
    /// Per-run monotonic sequence number.
    pub seq: EventSeq,
    /// Event tag, e.g. `message_delta`.
    pub kind: String,
    /// Event payload as JSON, tagged with the same `type` field.
    pub payload: Value,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
}

pg_row!(EventRow, |row| {
    id: row.try_get("id")?,
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    run_id: RunId::new(row.try_get("run_id")?),
    seq: EventSeq::new(row.try_get("seq")?),
    kind: row.try_get("kind")?,
    payload: row.try_get("payload")?,
    created_at: row.try_get("created_at")?,
});

/// A row of `collections`.
#[derive(Clone, Debug, PartialEq)]
pub struct CollectionRow {
    /// Collection identifier.
    pub id: CollectionId,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space the collection lives in.
    pub space_id: SpaceId,
    /// Project the collection belongs to, when it holds project files.
    pub project_id: Option<ProjectId>,
    /// Human readable name, unique inside the space.
    pub name: String,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
}

pg_row!(CollectionRow, |row| {
    id: CollectionId::new(row.try_get("id")?),
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    project_id: row
        .try_get::<Option<Uuid>, _>("project_id")?
        .map(ProjectId::new),
    name: row.try_get("name")?,
    created_at: row.try_get("created_at")?,
});

/// A row of `documents`, **without** the `content` column.
///
/// The extracted text can be large and no API response carries it, so the
/// metadata queries never select it; only [`DocumentWithContent`] (the worker's
/// claim) reads it.
#[derive(Clone, Debug, PartialEq)]
pub struct DocumentRow {
    /// Document identifier.
    pub id: DocumentId,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space the document lives in.
    pub space_id: SpaceId,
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
    /// Ingestion state.
    pub status: DocumentStatus,
    /// Why ingestion failed, when it did.
    pub error: Option<String>,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
    /// Last modification timestamp (UTC).
    pub updated_at: DateTime<Utc>,
}

pg_row!(DocumentRow, |row| {
    id: DocumentId::new(row.try_get("id")?),
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    collection_id: row
        .try_get::<Option<Uuid>, _>("collection_id")?
        .map(CollectionId::new),
    name: row.try_get("name")?,
    mime: row.try_get("mime")?,
    byte_size: row.try_get("byte_size")?,
    object_key: row.try_get("object_key")?,
    status: DocumentStatus::from_db(row.try_get("status")?)?,
    error: row.try_get("error")?,
    created_at: row.try_get("created_at")?,
    updated_at: row.try_get("updated_at")?,
});

/// A document together with the plain text the worker chunks and embeds.
#[derive(Clone, Debug, PartialEq)]
pub struct DocumentWithContent {
    /// Metadata row.
    pub document: DocumentRow,
    /// Extracted plain text.
    pub content: String,
}

impl<'r> sqlx::FromRow<'r, sqlx::postgres::PgRow> for DocumentWithContent {
    fn from_row(row: &'r sqlx::postgres::PgRow) -> Result<Self, sqlx::Error> {
        Ok(Self {
            document: <DocumentRow as sqlx::FromRow<'r, sqlx::postgres::PgRow>>::from_row(row)?,
            content: sqlx::Row::try_get(row, "content")?,
        })
    }
}

/// One retrieval candidate: a chunk, its document name and the raw score of
/// the ranking that produced it.
///
/// `score` is the raw ranking score (`1 - cosine distance` for the dense side,
/// `ts_rank_cd` for the lexical side); the fused score is computed by the RRF
/// query in `crates/knowledge/src/search.rs`.
#[derive(Clone, Debug, PartialEq)]
pub struct ScoredChunkRow {
    /// Chunk identifier.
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
    /// Raw score of the ranking that produced the row.
    pub score: f64,
}

/// A citation target for one retrieved chunk.
#[derive(Clone, Debug, PartialEq)]
pub struct CitationRow {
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

pg_row!(CitationRow, |row| {
    chunk_id: ChunkId::new(row.try_get("chunk_id")?),
    document_id: DocumentId::new(row.try_get("document_id")?),
    document_name: row.try_get("document_name")?,
    content: row.try_get("content")?,
    page: row.try_get("page")?,
    char_offset: row.try_get("char_offset")?,
});

pg_row!(ScoredChunkRow, |row| {
    chunk_id: ChunkId::new(row.try_get("chunk_id")?),
    document_id: DocumentId::new(row.try_get("document_id")?),
    document_name: row.try_get("document_name")?,
    content: row.try_get("content")?,
    page: row.try_get("page")?,
    char_offset: row.try_get("char_offset")?,
    score: row.try_get("score")?,
});

/// Extracts the `type` tag of a serialized [`lanting_types::RunEventKind`].
///
/// [`lanting_types::RunEventKind`] is internally tagged, so a serialized value always
/// carries a `type` field; `unknown` is only a defensive fallback.
pub(crate) fn event_kind_tag(payload: &Value) -> String {
    payload
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_owned()
}

#[cfg(test)]
mod tests {
    use lanting_types::RunEventKind;

    use super::*;

    #[test]
    fn role_mapping_roundtrips() {
        for role in [Role::System, Role::User, Role::Assistant, Role::Tool] {
            assert_eq!(role_from_db(role_to_db(role)).unwrap(), role);
        }
        assert!(role_from_db("narrator").is_err());
    }

    #[test]
    fn run_status_mapping_roundtrips() {
        for status in [
            RunStatus::Queued,
            RunStatus::Streaming,
            RunStatus::ToolCall,
            RunStatus::WaitingApproval,
            RunStatus::Completed,
            RunStatus::Failed,
            RunStatus::Cancelled,
        ] {
            assert_eq!(
                run_status_from_db(run_status_to_db(status)).unwrap(),
                status
            );
        }
        assert!(run_status_from_db("running").is_err());
    }

    #[test]
    fn step_status_mapping_roundtrips() {
        for status in [
            StepStatus::Pending,
            StepStatus::Running,
            StepStatus::Succeeded,
            StepStatus::Failed,
            StepStatus::Cancelled,
        ] {
            assert_eq!(StepStatus::from_db(status.as_db()).unwrap(), status);
        }
        assert!(StepStatus::from_db("done").is_err());
    }

    #[test]
    fn document_status_mapping_roundtrips() {
        for status in [
            DocumentStatus::Pending,
            DocumentStatus::Indexing,
            DocumentStatus::Ready,
            DocumentStatus::Failed,
        ] {
            assert_eq!(DocumentStatus::from_db(status.as_db()).unwrap(), status);
        }
        assert!(DocumentStatus::from_db("queued").is_err());
    }

    #[test]
    fn knowledge_ids_roundtrip_through_their_text_form() {
        let id = DocumentId::new(Uuid::from_u128(0x1234));
        assert_eq!(id.to_string(), "00000000-0000-0000-0000-000000001234");
        assert_eq!(id.to_string().parse::<DocumentId>().unwrap(), id);
        assert_eq!(id.into_inner(), Uuid::from_u128(0x1234));
        assert!("not-a-uuid".parse::<ChunkId>().is_err());
    }

    #[test]
    fn event_kind_tag_is_the_serde_tag() {
        let payload = serde_json::to_value(RunEventKind::MessageDelta {
            text: "hi".to_owned(),
        })
        .unwrap();

        assert_eq!(event_kind_tag(&payload), "message_delta");
    }
}
