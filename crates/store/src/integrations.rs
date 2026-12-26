//! Persistence for space-level MCP servers, skills, policy settings and
//! rolling session summaries.

use chrono::{DateTime, Utc};
use lanting_types::{SessionId, SpaceId, TenantId};
use serde_json::Value;
use sqlx::Row as _;
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::{
    McpServerId, McpServerRow, SessionSummaryRow, SkillId, SkillRow, SpaceSettingsRow,
};
use crate::tx::TenantTx;

/// Fields required to register an MCP server.
#[derive(Clone, Debug)]
pub struct NewMcpServer<'a> {
    /// Space of the registration.
    pub space_id: SpaceId,
    /// Unique name inside the space.
    pub name: &'a str,
    /// `http` or `stdio`.
    pub transport: &'a str,
    /// Streamable HTTP endpoint.
    pub endpoint: Option<&'a str>,
    /// Stdio command.
    pub command: Option<&'a str>,
    /// Stdio arguments.
    pub args: Value,
    /// Sealed bearer token ciphertext.
    pub bearer_ciphertext: Option<&'a [u8]>,
    /// Bearer token nonce.
    pub bearer_nonce: Option<&'a [u8]>,
    /// Tool allowlist; empty allows every tool.
    pub allowed_tools: &'a [String],
    /// `auto`, `ask` or `deny`.
    pub approval_policy: &'a str,
}

/// Mutable fields of an MCP registration.
#[derive(Clone, Debug, Default)]
pub struct McpServerPatch {
    /// Replacement endpoint.
    pub endpoint: Option<String>,
    /// Replacement stdio command.
    pub command: Option<String>,
    /// Replacement stdio arguments.
    pub args: Option<Value>,
    /// Replacement allowlist.
    pub allowed_tools: Option<Vec<String>>,
    /// Replacement approval policy.
    pub approval_policy: Option<String>,
    /// Replacement enabled flag.
    pub enabled: Option<bool>,
}

/// A worker-facing MCP server including optional sealed bearer material.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkerMcpServer {
    /// Redacted metadata row.
    pub row: McpServerRow,
    /// Sealed bearer token ciphertext.
    pub bearer_ciphertext: Option<Vec<u8>>,
    /// Bearer token nonce.
    pub bearer_nonce: Option<Vec<u8>>,
}

struct RawWorkerMcp {
    id: Uuid,
    tenant_id: Uuid,
    space_id: Uuid,
    name: String,
    transport: String,
    endpoint: Option<String>,
    command: Option<String>,
    args: Value,
    bearer_ciphertext: Option<Vec<u8>>,
    bearer_nonce: Option<Vec<u8>>,
    allowed_tools: Vec<String>,
    approval_policy: String,
    enabled: bool,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl<'r> sqlx::FromRow<'r, sqlx::postgres::PgRow> for RawWorkerMcp {
    fn from_row(row: &'r sqlx::postgres::PgRow) -> std::result::Result<Self, sqlx::Error> {
        Ok(Self {
            id: row.try_get("id")?,
            tenant_id: row.try_get("tenant_id")?,
            space_id: row.try_get("space_id")?,
            name: row.try_get("name")?,
            transport: row.try_get("transport")?,
            endpoint: row.try_get("endpoint")?,
            command: row.try_get("command")?,
            args: row.try_get("args")?,
            bearer_ciphertext: row.try_get("bearer_ciphertext")?,
            bearer_nonce: row.try_get("bearer_nonce")?,
            allowed_tools: row.try_get("allowed_tools")?,
            approval_policy: row.try_get("approval_policy")?,
            enabled: row.try_get("enabled")?,
            created_at: row.try_get("created_at")?,
            updated_at: row.try_get("updated_at")?,
        })
    }
}

/// Registers one MCP server.
pub async fn create_mcp_server(
    tx: &mut TenantTx<'_>,
    new: NewMcpServer<'_>,
) -> Result<McpServerRow> {
    let id = McpServerId::new(Uuid::new_v4());
    let tenant_id = tx.tenant_id();
    sqlx::query(
        "INSERT INTO mcp_servers
             (id, tenant_id, space_id, name, transport, endpoint, command, args,
              bearer_ciphertext, bearer_nonce, allowed_tools, approval_policy)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
    )
    .bind(id.into_inner())
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.name)
    .bind(new.transport)
    .bind(new.endpoint)
    .bind(new.command)
    .bind(new.args)
    .bind(new.bearer_ciphertext)
    .bind(new.bearer_nonce)
    .bind(new.allowed_tools)
    .bind(new.approval_policy)
    .execute(tx.conn())
    .await?;
    get_mcp_server(tx, id).await
}

/// Lists the MCP servers of a space.
pub async fn list_mcp_servers(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
) -> Result<Vec<McpServerRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, McpServerRow>(
        "SELECT id, tenant_id, space_id, name, transport, endpoint, command, args,
                bearer_ciphertext IS NOT NULL AS has_bearer, allowed_tools,
                approval_policy, enabled, created_at, updated_at
           FROM mcp_servers
          WHERE tenant_id = $1 AND space_id = $2
          ORDER BY created_at DESC, id",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Loads one MCP server.
pub async fn get_mcp_server(tx: &mut TenantTx<'_>, id: McpServerId) -> Result<McpServerRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, McpServerRow>(
        "SELECT id, tenant_id, space_id, name, transport, endpoint, command, args,
                bearer_ciphertext IS NOT NULL AS has_bearer, allowed_tools,
                approval_policy, enabled, created_at, updated_at
           FROM mcp_servers
          WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id.into_inner())
    .bind(id.into_inner())
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("mcp_server", id))
}

/// Applies a partial update to an MCP server.
pub async fn update_mcp_server(
    tx: &mut TenantTx<'_>,
    id: McpServerId,
    patch: McpServerPatch,
) -> Result<McpServerRow> {
    let tenant_id = tx.tenant_id();
    let changed = sqlx::query(
        "UPDATE mcp_servers
            SET endpoint = COALESCE($3, endpoint),
                command = COALESCE($4, command),
                args = COALESCE($5, args),
                allowed_tools = COALESCE($6, allowed_tools),
                approval_policy = COALESCE($7, approval_policy),
                enabled = COALESCE($8, enabled),
                updated_at = now()
          WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id.into_inner())
    .bind(id.into_inner())
    .bind(patch.endpoint)
    .bind(patch.command)
    .bind(patch.args)
    .bind(patch.allowed_tools)
    .bind(patch.approval_policy)
    .bind(patch.enabled)
    .execute(tx.conn())
    .await?
    .rows_affected();
    if changed == 0 {
        return Err(StoreError::not_found("mcp_server", id));
    }
    get_mcp_server(tx, id).await
}

/// Deletes one MCP server.
pub async fn delete_mcp_server(tx: &mut TenantTx<'_>, id: McpServerId) -> Result<()> {
    let tenant_id = tx.tenant_id();
    let changed = sqlx::query("DELETE FROM mcp_servers WHERE tenant_id = $1 AND id = $2")
        .bind(tenant_id.into_inner())
        .bind(id.into_inner())
        .execute(tx.conn())
        .await?
        .rows_affected();
    if changed == 0 {
        return Err(StoreError::not_found("mcp_server", id));
    }
    Ok(())
}

/// Loads enabled MCP servers and their sealed credentials for a worker.
pub async fn worker_mcp_servers(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
) -> Result<Vec<WorkerMcpServer>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, RawWorkerMcp>(
        "SELECT id, tenant_id, space_id, name, transport, endpoint, command, args,
                bearer_ciphertext, bearer_nonce, allowed_tools, approval_policy,
                enabled, created_at, updated_at
           FROM mcp_servers
          WHERE tenant_id = $1 AND space_id = $2 AND enabled
          ORDER BY created_at, id",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| WorkerMcpServer {
            row: McpServerRow {
                id: McpServerId::new(row.id),
                tenant_id: TenantId::new(row.tenant_id),
                space_id: SpaceId::new(row.space_id),
                name: row.name,
                transport: row.transport,
                endpoint: row.endpoint,
                command: row.command,
                args: row.args,
                has_bearer: row.bearer_ciphertext.is_some(),
                allowed_tools: row.allowed_tools,
                approval_policy: row.approval_policy,
                enabled: row.enabled,
                created_at: row.created_at,
                updated_at: row.updated_at,
            },
            bearer_ciphertext: row.bearer_ciphertext,
            bearer_nonce: row.bearer_nonce,
        })
        .collect())
}

/// Fields required to import a skill.
#[derive(Clone, Debug)]
pub struct NewSkill<'a> {
    /// Space of the skill.
    pub space_id: SpaceId,
    /// Stable skill name.
    pub name: &'a str,
    /// Catalog description.
    pub description: &'a str,
    /// Optional version.
    pub version: &'a str,
    /// Full SKILL.md body.
    pub body: &'a str,
    /// Script files relative to the skill root.
    pub scripts: &'a [String],
    /// Asset files relative to the skill root.
    pub assets: &'a [String],
    /// Optional signed NSH extension package reference.
    pub ui_package: Option<&'a str>,
    /// Repository the skill was imported from.
    pub source_url: Option<&'a str>,
}

/// Imports one skill; duplicate names are a conflict.
pub async fn create_skill(tx: &mut TenantTx<'_>, new: NewSkill<'_>) -> Result<SkillRow> {
    let id = SkillId::new(Uuid::new_v4());
    let tenant_id = tx.tenant_id();
    sqlx::query(
        "INSERT INTO skills
             (id, tenant_id, space_id, name, description, version, body, scripts,
              assets, ui_package, source_url)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(id.into_inner())
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.name)
    .bind(new.description)
    .bind(new.version)
    .bind(new.body)
    .bind(new.scripts)
    .bind(new.assets)
    .bind(new.ui_package)
    .bind(new.source_url)
    .execute(tx.conn())
    .await?;
    get_skill(tx, id).await
}

/// Lists the skills of a space.
pub async fn list_skills(tx: &mut TenantTx<'_>, space_id: SpaceId) -> Result<Vec<SkillRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, SkillRow>(
        "SELECT * FROM skills
          WHERE tenant_id = $1 AND space_id = $2
          ORDER BY name, id",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Loads one skill.
pub async fn get_skill(tx: &mut TenantTx<'_>, id: SkillId) -> Result<SkillRow> {
    let tenant_id = tx.tenant_id();
    let row =
        sqlx::query_as::<_, SkillRow>("SELECT * FROM skills WHERE tenant_id = $1 AND id = $2")
            .bind(tenant_id.into_inner())
            .bind(id.into_inner())
            .fetch_optional(tx.conn())
            .await?;
    row.ok_or_else(|| StoreError::not_found("skill", id))
}

/// Deletes one skill.
pub async fn delete_skill(tx: &mut TenantTx<'_>, id: SkillId) -> Result<()> {
    let tenant_id = tx.tenant_id();
    let changed = sqlx::query("DELETE FROM skills WHERE tenant_id = $1 AND id = $2")
        .bind(tenant_id.into_inner())
        .bind(id.into_inner())
        .execute(tx.conn())
        .await?
        .rows_affected();
    if changed == 0 {
        return Err(StoreError::not_found("skill", id));
    }
    Ok(())
}

/// Returns the settings of a space, creating the empty default row on demand.
pub async fn get_space_settings(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
) -> Result<SpaceSettingsRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, SpaceSettingsRow>(
        "INSERT INTO space_settings (tenant_id, space_id)
         VALUES ($1, $2)
         ON CONFLICT (tenant_id, space_id) DO UPDATE
            SET tenant_id = EXCLUDED.tenant_id
         RETURNING tenant_id, space_id, allowed_models, updated_at",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Replaces the model allowlist of a space. An empty list allows every model.
pub async fn update_allowed_models(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    allowed_models: &[String],
) -> Result<SpaceSettingsRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, SpaceSettingsRow>(
        "INSERT INTO space_settings (tenant_id, space_id, allowed_models, updated_at)
         VALUES ($1, $2, $3, now())
         ON CONFLICT (tenant_id, space_id) DO UPDATE
            SET allowed_models = EXCLUDED.allowed_models, updated_at = now()
         RETURNING tenant_id, space_id, allowed_models, updated_at",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(allowed_models)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Loads the rolling summary of a session.
pub async fn get_summary(
    tx: &mut TenantTx<'_>,
    session_id: SessionId,
) -> Result<Option<SessionSummaryRow>> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, SessionSummaryRow>(
        "SELECT * FROM session_summaries
          WHERE tenant_id = $1 AND session_id = $2",
    )
    .bind(tenant_id.into_inner())
    .bind(session_id.into_inner())
    .fetch_optional(tx.conn())
    .await?;
    Ok(row)
}

/// Inserts or replaces a session's rolling summary.
pub async fn upsert_summary(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    session_id: SessionId,
    summary: &str,
    covered_messages: i32,
) -> Result<SessionSummaryRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, SessionSummaryRow>(
        "INSERT INTO session_summaries
             (tenant_id, space_id, session_id, summary, covered_messages)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (tenant_id, session_id) DO UPDATE
            SET summary = EXCLUDED.summary,
                covered_messages = EXCLUDED.covered_messages,
                updated_at = now()
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(session_id.into_inner())
    .bind(summary)
    .bind(covered_messages)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}
