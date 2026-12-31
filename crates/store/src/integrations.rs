//! Persistence for space-level MCP servers, skills, policy settings and
//! rolling session summaries.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use lanting_types::{SessionId, SpaceId, TenantId, UserId};
use serde_json::Value;
use sqlx::Row as _;
use uuid::Uuid;

use crate::Store;
use crate::error::{Result, StoreError};
use crate::models::{
    McpServerId, McpServerRow, McpUserOAuthAccountRow, SessionSummaryRow, SkillId, SkillRow,
    SpaceSettingsRow,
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
    /// OAuth metadata and sealed tokens.
    pub oauth: &'a Value,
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
    /// Enable or disable OAuth without replacing the rest of the JSON.
    pub oauth_enabled: Option<bool>,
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
    /// OAuth metadata and sealed tokens.
    pub oauth: Value,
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
    oauth: Value,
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
            oauth: row.try_get("oauth")?,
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
              bearer_ciphertext, bearer_nonce, oauth, allowed_tools, approval_policy)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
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
    .bind(new.oauth)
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
                bearer_ciphertext IS NOT NULL AS has_bearer, oauth, allowed_tools,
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
                bearer_ciphertext IS NOT NULL AS has_bearer, oauth, allowed_tools,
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
                oauth = CASE
                    WHEN $9::boolean IS NULL THEN oauth
                    ELSE jsonb_set(oauth, '{enabled}', to_jsonb($9::boolean), true)
                END,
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
    .bind(patch.oauth_enabled)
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
                bearer_ciphertext, bearer_nonce, oauth, allowed_tools, approval_policy,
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
                oauth: row.oauth.clone(),
                allowed_tools: row.allowed_tools,
                approval_policy: row.approval_policy,
                enabled: row.enabled,
                created_at: row.created_at,
                updated_at: row.updated_at,
            },
            bearer_ciphertext: row.bearer_ciphertext,
            bearer_nonce: row.bearer_nonce,
            oauth: row.oauth,
        })
        .collect())
}

/// Replaces the OAuth metadata/token JSON of one MCP server.
pub async fn set_mcp_oauth(
    tx: &mut TenantTx<'_>,
    id: McpServerId,
    oauth: &Value,
) -> Result<McpServerRow> {
    let tenant_id = tx.tenant_id();
    let changed = sqlx::query(
        "UPDATE mcp_servers
            SET oauth = $3, updated_at = now()
          WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id.into_inner())
    .bind(id.into_inner())
    .bind(oauth)
    .execute(tx.conn())
    .await?
    .rows_affected();
    if changed == 0 {
        return Err(StoreError::not_found("mcp_server", id));
    }
    get_mcp_server(tx, id).await
}

/// Fields required to create or refresh one MCP OAuth account.
#[derive(Clone, Debug)]
pub struct NewMcpUserOAuthAccount<'a> {
    /// Stable connection identifier.
    pub id: Uuid,
    /// Connected MCP server.
    pub mcp_server_id: McpServerId,
    /// User who owns this connection.
    pub user_id: UserId,
    /// User-visible label.
    pub label: &'a str,
    /// Optional non-secret account hint.
    pub account_hint: &'a str,
    /// Sealed OAuth token JSON.
    pub oauth: &'a Value,
}

/// Lists one user's OAuth accounts in a space, default account first.
pub async fn list_mcp_user_oauth_accounts(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
) -> Result<Vec<McpUserOAuthAccountRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, McpUserOAuthAccountRow>(
        "SELECT id, tenant_id, space_id, mcp_server_id, user_id, label, account_hint,
                oauth, is_default, created_at, updated_at
           FROM mcp_user_oauth_accounts
          WHERE tenant_id = $1 AND space_id = $2 AND user_id = $3
          ORDER BY is_default DESC, created_at ASC, id ASC",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Lists one user's OAuth accounts for one MCP server.
pub async fn list_mcp_user_oauth_accounts_for_server(
    tx: &mut TenantTx<'_>,
    mcp_server_id: McpServerId,
    user_id: UserId,
) -> Result<Vec<McpUserOAuthAccountRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, McpUserOAuthAccountRow>(
        "SELECT id, tenant_id, space_id, mcp_server_id, user_id, label, account_hint,
                oauth, is_default, created_at, updated_at
           FROM mcp_user_oauth_accounts
          WHERE tenant_id = $1 AND mcp_server_id = $2 AND user_id = $3
          ORDER BY is_default DESC, created_at ASC, id ASC",
    )
    .bind(tenant_id.into_inner())
    .bind(mcp_server_id.into_inner())
    .bind(user_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Loads one OAuth account owned by the user.
pub async fn get_mcp_user_oauth_account(
    tx: &mut TenantTx<'_>,
    mcp_server_id: McpServerId,
    user_id: UserId,
    connection_id: Uuid,
) -> Result<Option<McpUserOAuthAccountRow>> {
    let tenant_id = tx.tenant_id();
    sqlx::query_as::<_, McpUserOAuthAccountRow>(
        "SELECT id, tenant_id, space_id, mcp_server_id, user_id, label, account_hint,
                oauth, is_default, created_at, updated_at
           FROM mcp_user_oauth_accounts
          WHERE tenant_id = $1
            AND mcp_server_id = $2
            AND user_id = $3
            AND id = $4",
    )
    .bind(tenant_id.into_inner())
    .bind(mcp_server_id.into_inner())
    .bind(user_id.into_inner())
    .bind(connection_id)
    .fetch_optional(tx.conn())
    .await
    .map_err(Into::into)
}

/// Loads the default OAuth account for one user and MCP server.
pub async fn get_default_mcp_user_oauth_account(
    tx: &mut TenantTx<'_>,
    mcp_server_id: McpServerId,
    user_id: UserId,
) -> Result<Option<McpUserOAuthAccountRow>> {
    let tenant_id = tx.tenant_id();
    sqlx::query_as::<_, McpUserOAuthAccountRow>(
        "SELECT id, tenant_id, space_id, mcp_server_id, user_id, label, account_hint,
                oauth, is_default, created_at, updated_at
           FROM mcp_user_oauth_accounts
          WHERE tenant_id = $1
            AND mcp_server_id = $2
            AND user_id = $3
            AND is_default",
    )
    .bind(tenant_id.into_inner())
    .bind(mcp_server_id.into_inner())
    .bind(user_id.into_inner())
    .fetch_optional(tx.conn())
    .await
    .map_err(Into::into)
}

/// Counts OAuth accounts already connected by one user to an MCP server.
pub async fn count_mcp_user_oauth_accounts(
    tx: &mut TenantTx<'_>,
    mcp_server_id: McpServerId,
    user_id: UserId,
) -> Result<i64> {
    let tenant_id = tx.tenant_id();
    sqlx::query_scalar::<_, i64>(
        "SELECT count(*)
           FROM mcp_user_oauth_accounts
          WHERE tenant_id = $1 AND mcp_server_id = $2 AND user_id = $3",
    )
    .bind(tenant_id.into_inner())
    .bind(mcp_server_id.into_inner())
    .bind(user_id.into_inner())
    .fetch_one(tx.conn())
    .await
    .map_err(Into::into)
}

/// Returns whether a connection label is already used by the user.
pub async fn mcp_user_oauth_label_exists(
    tx: &mut TenantTx<'_>,
    mcp_server_id: McpServerId,
    user_id: UserId,
    label: &str,
) -> Result<bool> {
    let tenant_id = tx.tenant_id();
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (
             SELECT 1 FROM mcp_user_oauth_accounts
              WHERE tenant_id = $1
                AND mcp_server_id = $2
                AND user_id = $3
                AND label = $4
         )",
    )
    .bind(tenant_id.into_inner())
    .bind(mcp_server_id.into_inner())
    .bind(user_id.into_inner())
    .bind(label)
    .fetch_one(tx.conn())
    .await
    .map_err(Into::into)
}

/// Inserts a new account or refreshes the tokens of an existing connection.
pub async fn upsert_mcp_user_oauth_account(
    tx: &mut TenantTx<'_>,
    new: NewMcpUserOAuthAccount<'_>,
) -> Result<McpUserOAuthAccountRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, McpUserOAuthAccountRow>(
        "INSERT INTO mcp_user_oauth_accounts
             (id, tenant_id, space_id, mcp_server_id, user_id, label, account_hint,
              oauth, is_default)
         SELECT $1, $2, s.space_id, s.id, $4, $5, $6, $7,
                NOT EXISTS (
                    SELECT 1 FROM mcp_user_oauth_accounts AS existing
                     WHERE existing.tenant_id = $2
                       AND existing.mcp_server_id = s.id
                       AND existing.user_id = $4
                )
           FROM mcp_servers AS s
          WHERE s.tenant_id = $2 AND s.id = $3
         ON CONFLICT (id) DO UPDATE
            SET label = EXCLUDED.label,
                account_hint = EXCLUDED.account_hint,
                oauth = EXCLUDED.oauth,
                updated_at = now()
         RETURNING id, tenant_id, space_id, mcp_server_id, user_id, label, account_hint,
                   oauth, is_default, created_at, updated_at",
    )
    .bind(new.id)
    .bind(tenant_id.into_inner())
    .bind(new.mcp_server_id.into_inner())
    .bind(new.user_id.into_inner())
    .bind(new.label)
    .bind(new.account_hint)
    .bind(new.oauth)
    .fetch_optional(tx.conn())
    .await?
    .ok_or_else(|| StoreError::not_found("mcp_server", new.mcp_server_id))?;
    Ok(row)
}

/// Marks one account as the default for the user and server.
pub async fn set_default_mcp_user_oauth_account(
    tx: &mut TenantTx<'_>,
    mcp_server_id: McpServerId,
    user_id: UserId,
    connection_id: Uuid,
) -> Result<McpUserOAuthAccountRow> {
    let tenant_id = tx.tenant_id();
    let exists = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (
             SELECT 1 FROM mcp_user_oauth_accounts
              WHERE tenant_id = $1 AND mcp_server_id = $2
                AND user_id = $3 AND id = $4
         )",
    )
    .bind(tenant_id.into_inner())
    .bind(mcp_server_id.into_inner())
    .bind(user_id.into_inner())
    .bind(connection_id)
    .fetch_one(tx.conn())
    .await?;
    if !exists {
        return Err(StoreError::not_found("mcp_oauth_connection", connection_id));
    }
    sqlx::query(
        "UPDATE mcp_user_oauth_accounts
            SET is_default = false, updated_at = now()
          WHERE tenant_id = $1 AND mcp_server_id = $2
            AND user_id = $3 AND id <> $4 AND is_default",
    )
    .bind(tenant_id.into_inner())
    .bind(mcp_server_id.into_inner())
    .bind(user_id.into_inner())
    .bind(connection_id)
    .execute(tx.conn())
    .await?;
    let row = sqlx::query_as::<_, McpUserOAuthAccountRow>(
        "UPDATE mcp_user_oauth_accounts
            SET is_default = true, updated_at = now()
          WHERE tenant_id = $1 AND mcp_server_id = $2
            AND user_id = $3 AND id = $4
         RETURNING id, tenant_id, space_id, mcp_server_id, user_id, label, account_hint,
                   oauth, is_default, created_at, updated_at",
    )
    .bind(tenant_id.into_inner())
    .bind(mcp_server_id.into_inner())
    .bind(user_id.into_inner())
    .bind(connection_id)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Removes one account and promotes the oldest remaining account to default.
pub async fn delete_mcp_user_oauth_account(
    tx: &mut TenantTx<'_>,
    mcp_server_id: McpServerId,
    user_id: UserId,
    connection_id: Uuid,
) -> Result<McpUserOAuthAccountRow> {
    let tenant_id = tx.tenant_id();
    let deleted = sqlx::query_as::<_, McpUserOAuthAccountRow>(
        "DELETE FROM mcp_user_oauth_accounts
          WHERE tenant_id = $1 AND mcp_server_id = $2
            AND user_id = $3 AND id = $4
         RETURNING id, tenant_id, space_id, mcp_server_id, user_id, label, account_hint,
                   oauth, is_default, created_at, updated_at",
    )
    .bind(tenant_id.into_inner())
    .bind(mcp_server_id.into_inner())
    .bind(user_id.into_inner())
    .bind(connection_id)
    .fetch_optional(tx.conn())
    .await?
    .ok_or_else(|| StoreError::not_found("mcp_oauth_connection", connection_id))?;
    if deleted.is_default {
        sqlx::query(
            "UPDATE mcp_user_oauth_accounts
                SET is_default = true, updated_at = now()
              WHERE id = (
                  SELECT id FROM mcp_user_oauth_accounts
                   WHERE tenant_id = $1 AND mcp_server_id = $2 AND user_id = $3
                   ORDER BY created_at ASC, id ASC
                   LIMIT 1
              )",
        )
        .bind(tenant_id.into_inner())
        .bind(mcp_server_id.into_inner())
        .bind(user_id.into_inner())
        .execute(tx.conn())
        .await?;
    }
    Ok(deleted)
}

/// Refreshes tokens of one existing connection.
pub async fn set_mcp_user_oauth_account_tokens(
    tx: &mut TenantTx<'_>,
    mcp_server_id: McpServerId,
    user_id: UserId,
    connection_id: Uuid,
    oauth: &Value,
) -> Result<()> {
    let tenant_id = tx.tenant_id();
    let changed = sqlx::query(
        "UPDATE mcp_user_oauth_accounts
            SET oauth = $5, updated_at = now()
          WHERE tenant_id = $1 AND mcp_server_id = $2
            AND user_id = $3 AND id = $4",
    )
    .bind(tenant_id.into_inner())
    .bind(mcp_server_id.into_inner())
    .bind(user_id.into_inner())
    .bind(connection_id)
    .bind(oauth)
    .execute(tx.conn())
    .await?
    .rows_affected();
    if changed == 0 {
        return Err(StoreError::not_found("mcp_oauth_connection", connection_id));
    }
    Ok(())
}

/// Lists the sealed OAuth credential JSON for one user in a space.
pub async fn list_mcp_user_oauth(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
) -> Result<HashMap<McpServerId, Value>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query(
        "SELECT mcp_server_id, oauth
           FROM mcp_user_oauth_accounts
          WHERE tenant_id = $1 AND space_id = $2 AND user_id = $3 AND is_default",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    let mut credentials = HashMap::with_capacity(rows.len());
    for row in rows {
        credentials.insert(
            McpServerId::new(row.try_get("mcp_server_id")?),
            row.try_get("oauth")?,
        );
    }
    Ok(credentials)
}

/// Loads one user's sealed OAuth credential JSON for an MCP server.
pub async fn get_mcp_user_oauth(
    tx: &mut TenantTx<'_>,
    id: McpServerId,
    user_id: UserId,
) -> Result<Option<Value>> {
    let tenant_id = tx.tenant_id();
    sqlx::query_scalar::<_, Value>(
        "SELECT oauth
           FROM mcp_user_oauth_accounts
          WHERE tenant_id = $1 AND mcp_server_id = $2
            AND user_id = $3 AND is_default",
    )
    .bind(tenant_id.into_inner())
    .bind(id.into_inner())
    .bind(user_id.into_inner())
    .fetch_optional(tx.conn())
    .await
    .map_err(Into::into)
}

/// Replaces one user's sealed OAuth credentials for an MCP server.
///
/// The server lookup also copies its `space_id`, so a credential row cannot
/// drift to another space even if a caller supplies stale routing data.
pub async fn set_mcp_user_oauth(
    tx: &mut TenantTx<'_>,
    id: McpServerId,
    user_id: UserId,
    oauth: &Value,
) -> Result<()> {
    let tenant_id = tx.tenant_id();
    let changed = sqlx::query(
        "INSERT INTO mcp_user_oauth (tenant_id, space_id, mcp_server_id, user_id, oauth)
         SELECT $1, s.space_id, s.id, $3, $4
           FROM mcp_servers AS s
          WHERE s.tenant_id = $1 AND s.id = $2
         ON CONFLICT (tenant_id, mcp_server_id, user_id)
         DO UPDATE SET oauth = EXCLUDED.oauth, updated_at = now()",
    )
    .bind(tenant_id.into_inner())
    .bind(id.into_inner())
    .bind(user_id.into_inner())
    .bind(oauth)
    .execute(tx.conn())
    .await?
    .rows_affected();
    if changed == 0 {
        return Err(StoreError::not_found("mcp_server", id));
    }
    Ok(())
}

/// Deletes one user's OAuth credentials without touching server metadata.
pub async fn delete_mcp_user_oauth(
    tx: &mut TenantTx<'_>,
    id: McpServerId,
    user_id: UserId,
) -> Result<()> {
    let tenant_id = tx.tenant_id();
    sqlx::query(
        "DELETE FROM mcp_user_oauth_accounts
          WHERE tenant_id = $1 AND mcp_server_id = $2 AND user_id = $3",
    )
    .bind(tenant_id.into_inner())
    .bind(id.into_inner())
    .bind(user_id.into_inner())
    .execute(tx.conn())
    .await?;
    sqlx::query(
        "DELETE FROM mcp_user_oauth
          WHERE tenant_id = $1 AND mcp_server_id = $2 AND user_id = $3",
    )
    .bind(tenant_id.into_inner())
    .bind(id.into_inner())
    .bind(user_id.into_inner())
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Pending OAuth authorization state consumed by the public callback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpOAuthState {
    /// Tenant of the MCP server.
    pub tenant_id: TenantId,
    /// Space of the MCP server.
    pub space_id: SpaceId,
    /// MCP server being connected.
    pub mcp_server_id: McpServerId,
    /// User who started the flow.
    pub user_id: UserId,
    /// Connection identifier allocated when the flow started.
    pub connection_id: Uuid,
    /// Requested user-visible label.
    pub connection_label: Option<String>,
    /// Optional non-secret account hint.
    pub account_hint: Option<String>,
    /// PKCE code verifier.
    pub code_verifier: String,
    /// Redirect URI registered with the authorization server.
    pub redirect_uri: String,
}

/// Fields required to create a pending OAuth state.
#[derive(Clone, Debug)]
pub struct NewMcpOAuthState<'a> {
    /// SHA-256 hex digest of the random state parameter.
    pub state_hash: &'a str,
    /// Tenant of the MCP server.
    pub tenant_id: TenantId,
    /// Space of the MCP server.
    pub space_id: SpaceId,
    /// MCP server being connected.
    pub mcp_server_id: McpServerId,
    /// User who started the flow.
    pub user_id: UserId,
    /// Connection identifier allocated when the flow started.
    pub connection_id: Uuid,
    /// Requested user-visible label.
    pub connection_label: Option<&'a str>,
    /// Optional non-secret account hint.
    pub account_hint: Option<&'a str>,
    /// PKCE code verifier.
    pub code_verifier: &'a str,
    /// Redirect URI registered with the authorization server.
    pub redirect_uri: &'a str,
    /// Expiry timestamp.
    pub expires_at: DateTime<Utc>,
}

impl Store {
    /// Stores a pending OAuth state and prunes expired rows.
    pub async fn create_mcp_oauth_state(&self, new: NewMcpOAuthState<'_>) -> Result<()> {
        sqlx::query("DELETE FROM mcp_oauth_states WHERE expires_at <= now()")
            .execute(&self.pool)
            .await?;
        sqlx::query(
            "INSERT INTO mcp_oauth_states
                 (state_hash, tenant_id, space_id, mcp_server_id, user_id,
                  connection_id, connection_label, account_hint,
                  code_verifier, redirect_uri, expires_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
        )
        .bind(new.state_hash)
        .bind(new.tenant_id.into_inner())
        .bind(new.space_id.into_inner())
        .bind(new.mcp_server_id.into_inner())
        .bind(new.user_id.into_inner())
        .bind(new.connection_id)
        .bind(new.connection_label)
        .bind(new.account_hint)
        .bind(new.code_verifier)
        .bind(new.redirect_uri)
        .bind(new.expires_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Atomically consumes an unexpired OAuth state.
    pub async fn consume_mcp_oauth_state(&self, state_hash: &str) -> Result<Option<McpOAuthState>> {
        let row = sqlx::query(
            "DELETE FROM mcp_oauth_states
              WHERE state_hash = $1 AND expires_at > now()
             RETURNING tenant_id, space_id, mcp_server_id, user_id,
                       connection_id, connection_label, account_hint,
                       code_verifier, redirect_uri",
        )
        .bind(state_hash)
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        Ok(Some(McpOAuthState {
            tenant_id: TenantId::new(row.try_get("tenant_id")?),
            space_id: SpaceId::new(row.try_get("space_id")?),
            mcp_server_id: McpServerId::new(row.try_get("mcp_server_id")?),
            user_id: UserId::new(row.try_get("user_id")?),
            connection_id: row
                .try_get::<Option<Uuid>, _>("connection_id")?
                .unwrap_or_else(Uuid::new_v4),
            connection_label: row.try_get("connection_label")?,
            account_hint: row.try_get("account_hint")?,
            code_verifier: row.try_get("code_verifier")?,
            redirect_uri: row.try_get("redirect_uri")?,
        }))
    }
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
    /// Repository the skill was imported from.
    pub source_url: Option<&'a str>,
}

/// Mutable fields of an imported skill.
#[derive(Clone, Debug, Default)]
pub struct SkillPatch {
    /// Replacement stable name.
    pub name: Option<String>,
    /// Replacement catalog description.
    pub description: Option<String>,
    /// Replacement version string.
    pub version: Option<String>,
    /// Replacement full instruction body.
    pub body: Option<String>,
    /// Replacement enabled flag.
    pub enabled: Option<bool>,
}

/// Imports one skill; duplicate names are a conflict.
pub async fn create_skill(tx: &mut TenantTx<'_>, new: NewSkill<'_>) -> Result<SkillRow> {
    let id = SkillId::new(Uuid::new_v4());
    let tenant_id = tx.tenant_id();
    sqlx::query(
        "INSERT INTO skills
             (id, tenant_id, space_id, name, description, version, body, scripts,
              assets, source_url)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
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

/// Updates one skill in a space and returns the new row.
pub async fn update_skill(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    id: SkillId,
    patch: SkillPatch,
) -> Result<SkillRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, SkillRow>(
        "UPDATE skills
            SET name = COALESCE($3, name),
                description = COALESCE($4, description),
                version = COALESCE($5, version),
                body = COALESCE($6, body),
                enabled = COALESCE($7, enabled),
                updated_at = now()
          WHERE tenant_id = $1 AND space_id = $2 AND id = $8
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(patch.name.as_deref())
    .bind(patch.description.as_deref())
    .bind(patch.version.as_deref())
    .bind(patch.body.as_deref())
    .bind(patch.enabled)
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

/// Returns the effective settings of a space, including inherited parent
/// defaults and instructions.
pub async fn get_space_settings(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
) -> Result<SpaceSettingsRow> {
    crate::space_config::effective_space_settings(tx, space_id).await
}

/// Returns only the row owned by `space_id`, creating the default row on demand.
pub async fn get_own_space_settings(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
) -> Result<SpaceSettingsRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, SpaceSettingsRow>(
        "INSERT INTO space_settings (tenant_id, space_id)
         VALUES ($1, $2)
         ON CONFLICT (tenant_id, space_id) DO UPDATE
            SET tenant_id = EXCLUDED.tenant_id
         RETURNING tenant_id, space_id, allowed_models, allowed_ip_cidrs,
                   agent_store_browsing_enabled, agent_store_publishing_enabled,
                   default_model, embedding_model, speech_model, transcription_model,
                   workspace_instructions, retention_days,
                   run_quota_per_day, member_run_quota_per_day,
                   legal_hold_enabled, legal_hold_reason,
                   legal_hold_updated_at, updated_at",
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
         RETURNING tenant_id, space_id, allowed_models, allowed_ip_cidrs,
                   agent_store_browsing_enabled, agent_store_publishing_enabled,
                   default_model, embedding_model, speech_model, transcription_model,
                   workspace_instructions, retention_days,
                   run_quota_per_day, member_run_quota_per_day,
                   legal_hold_enabled, legal_hold_reason,
                   legal_hold_updated_at, updated_at",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(allowed_models)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Replaces the client IP CIDR allowlist of a space.
pub async fn update_ip_allowlist(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    allowed_ip_cidrs: &[String],
) -> Result<SpaceSettingsRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, SpaceSettingsRow>(
        "INSERT INTO space_settings (tenant_id, space_id, allowed_ip_cidrs, updated_at)
         VALUES ($1, $2, $3, now())
         ON CONFLICT (tenant_id, space_id) DO UPDATE
            SET allowed_ip_cidrs = EXCLUDED.allowed_ip_cidrs, updated_at = now()
         RETURNING tenant_id, space_id, allowed_models, allowed_ip_cidrs,
                   agent_store_browsing_enabled, agent_store_publishing_enabled,
                   default_model, embedding_model, speech_model, transcription_model,
                   workspace_instructions, retention_days,
                   run_quota_per_day, member_run_quota_per_day,
                   legal_hold_enabled, legal_hold_reason,
                   legal_hold_updated_at, updated_at",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(allowed_ip_cidrs)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Reads the client IP CIDR allowlist without creating a settings row.
pub async fn get_ip_allowlist(tx: &mut TenantTx<'_>, space_id: SpaceId) -> Result<Vec<String>> {
    let tenant_id = tx.tenant_id();
    let allowed = sqlx::query_scalar(
        "SELECT allowed_ip_cidrs
           FROM space_settings
          WHERE tenant_id = $1 AND space_id = $2",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .fetch_optional(tx.conn())
    .await?;
    Ok(allowed.unwrap_or_default())
}

/// Replaces the Agent Store browsing and publishing policy of a space.
pub async fn update_agent_store_policy(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    browsing_enabled: bool,
    publishing_enabled: bool,
) -> Result<SpaceSettingsRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, SpaceSettingsRow>(
        "INSERT INTO space_settings
             (tenant_id, space_id, agent_store_browsing_enabled,
              agent_store_publishing_enabled, updated_at)
         VALUES ($1, $2, $3, $4, now())
         ON CONFLICT (tenant_id, space_id) DO UPDATE
            SET agent_store_browsing_enabled = EXCLUDED.agent_store_browsing_enabled,
                agent_store_publishing_enabled = EXCLUDED.agent_store_publishing_enabled,
                updated_at = now()
         RETURNING tenant_id, space_id, allowed_models, allowed_ip_cidrs,
                   agent_store_browsing_enabled, agent_store_publishing_enabled,
                   default_model, embedding_model, speech_model, transcription_model,
                   workspace_instructions, retention_days,
                   run_quota_per_day, member_run_quota_per_day,
                   legal_hold_enabled, legal_hold_reason,
                   legal_hold_updated_at, updated_at",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(browsing_enabled)
    .bind(publishing_enabled)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Sets or clears the workspace default model and instructions.
///
/// `default_model` uses double-optional semantics so `Some(None)` clears it
/// while `None` leaves it unchanged. The instructions use the same presence
/// rule, with an empty string clearing the text.
pub async fn update_workspace_defaults(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    default_model: Option<Option<String>>,
    workspace_instructions: Option<&str>,
) -> Result<SpaceSettingsRow> {
    let tenant_id = tx.tenant_id();
    let set_default_model = default_model.is_some();
    let default_model = default_model.and_then(|value| value);
    let set_workspace_instructions = workspace_instructions.is_some();
    let workspace_instructions = workspace_instructions.unwrap_or_default();
    let row = sqlx::query_as::<_, SpaceSettingsRow>(
        "INSERT INTO space_settings
             (tenant_id, space_id, default_model, workspace_instructions, updated_at)
         VALUES ($1, $2, $3, $4, now())
         ON CONFLICT (tenant_id, space_id) DO UPDATE
            SET default_model = CASE
                    WHEN $5 THEN EXCLUDED.default_model
                    ELSE space_settings.default_model
                END,
                workspace_instructions = CASE
                    WHEN $6 THEN EXCLUDED.workspace_instructions
                    ELSE space_settings.workspace_instructions
                END,
                updated_at = now()
         RETURNING tenant_id, space_id, allowed_models, allowed_ip_cidrs,
                   agent_store_browsing_enabled, agent_store_publishing_enabled,
                   default_model, embedding_model, speech_model, transcription_model,
                   workspace_instructions, retention_days,
                   run_quota_per_day, member_run_quota_per_day,
                   legal_hold_enabled, legal_hold_reason,
                   legal_hold_updated_at, updated_at",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(default_model)
    .bind(workspace_instructions)
    .bind(set_default_model)
    .bind(set_workspace_instructions)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Sets or clears the workspace embedding and speech model references.
pub async fn update_function_models(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    embedding_model: Option<Option<String>>,
    speech_model: Option<Option<String>>,
    transcription_model: Option<Option<String>>,
) -> Result<SpaceSettingsRow> {
    let tenant_id = tx.tenant_id();
    let set_embedding = embedding_model.is_some();
    let embedding_model = embedding_model.and_then(|value| value);
    let set_speech = speech_model.is_some();
    let speech_model = speech_model.and_then(|value| value);
    let set_transcription = transcription_model.is_some();
    let transcription_model = transcription_model.and_then(|value| value);
    let row = sqlx::query_as::<_, SpaceSettingsRow>(
        "INSERT INTO space_settings
             (tenant_id, space_id, embedding_model, speech_model,
              transcription_model, updated_at)
         VALUES ($1, $2, $3, $4, $5, now())
         ON CONFLICT (tenant_id, space_id) DO UPDATE
            SET embedding_model = CASE
                    WHEN $6 THEN EXCLUDED.embedding_model
                    ELSE space_settings.embedding_model
                END,
                speech_model = CASE
                    WHEN $7 THEN EXCLUDED.speech_model
                    ELSE space_settings.speech_model
                END,
                transcription_model = CASE
                    WHEN $8 THEN EXCLUDED.transcription_model
                    ELSE space_settings.transcription_model
                END,
                updated_at = now()
         RETURNING tenant_id, space_id, allowed_models, allowed_ip_cidrs,
                   agent_store_browsing_enabled, agent_store_publishing_enabled,
                   default_model, embedding_model, speech_model, transcription_model,
                   workspace_instructions, retention_days,
                   run_quota_per_day, member_run_quota_per_day,
                   legal_hold_enabled, legal_hold_reason,
                   legal_hold_updated_at, updated_at",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(embedding_model)
    .bind(speech_model)
    .bind(transcription_model)
    .bind(set_embedding)
    .bind(set_speech)
    .bind(set_transcription)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Invalidates every vector in a space and requeues indexed documents.
///
/// Embedding models are not interchangeable even when their vector dimensions
/// happen to match. Clearing the vectors before activating a new setting keeps
/// dense search unavailable until the worker rebuilds them, while lexical
/// search continues to work.
pub async fn reset_workspace_embeddings(tx: &mut TenantTx<'_>, space_id: SpaceId) -> Result<()> {
    let tenant_id = tx.tenant_id();
    sqlx::query(
        "UPDATE chunks
            SET embedding = NULL
          WHERE tenant_id = $1 AND space_id = $2 AND embedding IS NOT NULL",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .execute(tx.conn())
    .await?;
    sqlx::query(
        "UPDATE memories
            SET embedding = NULL
          WHERE tenant_id = $1 AND space_id = $2 AND embedding IS NOT NULL",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .execute(tx.conn())
    .await?;
    sqlx::query(
        "UPDATE documents
            SET status = 'pending', error = NULL, updated_at = now()
          WHERE tenant_id = $1
            AND space_id = $2
            AND status IN ('ready', 'failed')",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Sets or clears the conversation retention days of a space.
pub async fn update_retention_days(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    retention_days: Option<i32>,
) -> Result<SpaceSettingsRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, SpaceSettingsRow>(
        "INSERT INTO space_settings (tenant_id, space_id, retention_days, updated_at)
         VALUES ($1, $2, $3, now())
         ON CONFLICT (tenant_id, space_id) DO UPDATE
            SET retention_days = EXCLUDED.retention_days, updated_at = now()
         RETURNING tenant_id, space_id, allowed_models, allowed_ip_cidrs,
                   agent_store_browsing_enabled, agent_store_publishing_enabled,
                   default_model, embedding_model, speech_model, transcription_model,
                   workspace_instructions, retention_days,
                   run_quota_per_day, member_run_quota_per_day,
                   legal_hold_enabled, legal_hold_reason,
                   legal_hold_updated_at, updated_at",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(retention_days)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Sets or clears the per-space daily run quota.
pub async fn update_run_quota(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    run_quota_per_day: Option<i32>,
) -> Result<SpaceSettingsRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, SpaceSettingsRow>(
        "INSERT INTO space_settings
             (tenant_id, space_id, run_quota_per_day, updated_at)
         VALUES ($1, $2, $3, now())
         ON CONFLICT (tenant_id, space_id) DO UPDATE
            SET run_quota_per_day = EXCLUDED.run_quota_per_day,
                updated_at = now()
         RETURNING tenant_id, space_id, allowed_models, allowed_ip_cidrs,
                   agent_store_browsing_enabled, agent_store_publishing_enabled,
                   default_model, embedding_model, speech_model, transcription_model,
                   workspace_instructions, retention_days,
                   run_quota_per_day, member_run_quota_per_day,
                   legal_hold_enabled, legal_hold_reason,
                   legal_hold_updated_at, updated_at",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(run_quota_per_day)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Sets or clears the per-member daily run quota.
pub async fn update_member_run_quota(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    member_run_quota_per_day: Option<i32>,
) -> Result<SpaceSettingsRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, SpaceSettingsRow>(
        "INSERT INTO space_settings
             (tenant_id, space_id, member_run_quota_per_day, updated_at)
         VALUES ($1, $2, $3, now())
         ON CONFLICT (tenant_id, space_id) DO UPDATE
            SET member_run_quota_per_day = EXCLUDED.member_run_quota_per_day,
                updated_at = now()
         RETURNING tenant_id, space_id, allowed_models, allowed_ip_cidrs,
                   agent_store_browsing_enabled, agent_store_publishing_enabled,
                   default_model, embedding_model, speech_model, transcription_model,
                   workspace_instructions, retention_days,
                   run_quota_per_day, member_run_quota_per_day,
                   legal_hold_enabled, legal_hold_reason,
                   legal_hold_updated_at, updated_at",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(member_run_quota_per_day)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Enables or disables the legal hold of a space.
pub async fn update_legal_hold(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    enabled: bool,
    reason: &str,
) -> Result<SpaceSettingsRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, SpaceSettingsRow>(
        "INSERT INTO space_settings
             (tenant_id, space_id, legal_hold_enabled, legal_hold_reason,
              legal_hold_updated_at, updated_at)
         VALUES ($1, $2, $3, CASE WHEN $3 THEN $4 ELSE '' END, now(), now())
         ON CONFLICT (tenant_id, space_id) DO UPDATE
            SET legal_hold_enabled = EXCLUDED.legal_hold_enabled,
                legal_hold_reason = EXCLUDED.legal_hold_reason,
                legal_hold_updated_at = now(),
                updated_at = now()
         RETURNING tenant_id, space_id, allowed_models, allowed_ip_cidrs,
                   agent_store_browsing_enabled, agent_store_publishing_enabled,
                   default_model, embedding_model, speech_model, transcription_model,
                   workspace_instructions, retention_days,
                   run_quota_per_day, member_run_quota_per_day,
                   legal_hold_enabled, legal_hold_reason,
                   legal_hold_updated_at, updated_at",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(enabled)
    .bind(reason.trim())
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Returns whether deletions and retention cleanup are paused for a space.
pub async fn is_legal_hold_enabled(tx: &mut TenantTx<'_>, space_id: SpaceId) -> Result<bool> {
    let tenant_id = tx.tenant_id();
    let enabled = sqlx::query_scalar(
        "SELECT legal_hold_enabled
           FROM space_settings
          WHERE tenant_id = $1 AND space_id = $2",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .fetch_optional(tx.conn())
    .await?;
    Ok(enabled.unwrap_or(false))
}

/// Lists spaces that have a retention policy, with their retention days.
pub async fn retention_policies(tx: &mut TenantTx<'_>) -> Result<Vec<(SpaceId, i32)>> {
    let tenant_id = tx.tenant_id();
    let rows: Vec<(Uuid, i32)> = sqlx::query_as(
        "SELECT space_id, retention_days
           FROM space_settings
          WHERE tenant_id = $1
            AND retention_days IS NOT NULL
            AND NOT legal_hold_enabled
          ORDER BY space_id",
    )
    .bind(tenant_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows
        .into_iter()
        .map(|(space_id, days)| (SpaceId::new(space_id), days))
        .collect())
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
            SET summary = CASE
                    WHEN EXCLUDED.covered_messages >= session_summaries.covered_messages
                    THEN EXCLUDED.summary
                    ELSE session_summaries.summary
                END,
                covered_messages = GREATEST(
                    session_summaries.covered_messages,
                    EXCLUDED.covered_messages
                ),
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
