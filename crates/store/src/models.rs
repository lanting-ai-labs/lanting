//! Row types returned by the repositories.
//!
//! Every struct mirrors one table one to one, so `SELECT *` / `RETURNING *`
//! can be mapped by column name. Decoding is done with hand written
//! [`sqlx::FromRow`] implementations (no `query!` macro, the workspace builds
//! offline without a database).

use chrono::{DateTime, Utc};
use lanting_types::{
    EventSeq, MessageId, Part, ProjectId, Role, RunId, RunStatus, SessionId, SpaceId, StepId,
    TenantId,
};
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
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
}

pg_row!(SpaceRow, |row| {
    id: SpaceId::new(row.try_get("id")?),
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    name: row.try_get("name")?,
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
    created_at: row.try_get("created_at")?,
    updated_at: row.try_get("updated_at")?,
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
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
}

pg_row!(ProjectRow, |row| {
    id: ProjectId::new(row.try_get("id")?),
    tenant_id: TenantId::new(row.try_get("tenant_id")?),
    space_id: SpaceId::new(row.try_get("space_id")?),
    name: row.try_get("name")?,
    instructions: row.try_get("instructions")?,
    default_model: row.try_get("default_model")?,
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
    label: row.try_get("label")?,
    created_at: row.try_get("created_at")?,
    revoked_at: row.try_get("revoked_at")?,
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
    status: run_status_from_db(row.try_get("status")?)?,
    model: row.try_get("model")?,
    budget: row.try_get("budget")?,
    usage: row.try_get("usage")?,
    error: row.try_get("error")?,
    created_at: row.try_get("created_at")?,
    started_at: row.try_get("started_at")?,
    finished_at: row.try_get("finished_at")?,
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
    fn event_kind_tag_is_the_serde_tag() {
        let payload = serde_json::to_value(RunEventKind::MessageDelta {
            text: "hi".to_owned(),
        })
        .unwrap();

        assert_eq!(event_kind_tag(&payload), "message_delta");
    }
}
