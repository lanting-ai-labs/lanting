//! Managed MCP lifecycle hooks for agent runs.

use lanting_types::{SpaceId, UserId};
use serde_json::Value;
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::AgentHookRow;
use crate::tx::TenantTx;

/// Fields required to create one managed MCP hook.
#[derive(Clone, Debug)]
pub struct NewAgentHook<'a> {
    /// Owning space.
    pub space_id: SpaceId,
    /// Stable display name.
    pub name: &'a str,
    /// Lifecycle event name.
    pub event: &'a str,
    /// Optional regex matcher.
    pub matcher: &'a str,
    /// Connected MCP server name.
    pub server_name: &'a str,
    /// MCP tool to invoke.
    pub tool_name: &'a str,
    /// JSON object template for tool arguments.
    pub input_template: &'a Value,
    /// Per-hook execution timeout.
    pub timeout_secs: i32,
    /// Whether the hook is enabled.
    pub enabled: bool,
    /// Administrator who created the hook.
    pub created_by_user_id: UserId,
}

/// Fields used to replace one managed MCP hook.
#[derive(Clone, Debug)]
pub struct UpdateAgentHook<'a> {
    /// Stable display name.
    pub name: &'a str,
    /// Lifecycle event name.
    pub event: &'a str,
    /// Optional regex matcher.
    pub matcher: &'a str,
    /// Connected MCP server name.
    pub server_name: &'a str,
    /// MCP tool to invoke.
    pub tool_name: &'a str,
    /// JSON object template for tool arguments.
    pub input_template: &'a Value,
    /// Per-hook execution timeout.
    pub timeout_secs: i32,
    /// Whether the hook is enabled.
    pub enabled: bool,
}

/// Lists all hooks in one space.
pub async fn list(tx: &mut TenantTx<'_>, space_id: SpaceId) -> Result<Vec<AgentHookRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, AgentHookRow>(
        "SELECT id, tenant_id, space_id, name, event, matcher, server_name, tool_name,
                input_template, timeout_secs, enabled, created_by_user_id, created_at, updated_at
           FROM agent_hooks
          WHERE tenant_id = $1 AND space_id = $2
          ORDER BY event, created_at, id",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Loads one hook by id.
pub async fn get(tx: &mut TenantTx<'_>, id: Uuid) -> Result<AgentHookRow> {
    let tenant_id = tx.tenant_id();
    sqlx::query_as::<_, AgentHookRow>(
        "SELECT id, tenant_id, space_id, name, event, matcher, server_name, tool_name,
                input_template, timeout_secs, enabled, created_by_user_id, created_at, updated_at
           FROM agent_hooks
          WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id.into_inner())
    .bind(id)
    .fetch_optional(tx.conn())
    .await?
    .ok_or_else(|| StoreError::not_found("agent_hook", id))
}

/// Lists enabled hooks matching one lifecycle event.
pub async fn list_enabled_for_event(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    event: &str,
) -> Result<Vec<AgentHookRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, AgentHookRow>(
        "SELECT id, tenant_id, space_id, name, event, matcher, server_name, tool_name,
                input_template, timeout_secs, enabled, created_by_user_id, created_at, updated_at
           FROM agent_hooks
          WHERE tenant_id = $1 AND space_id = $2 AND event = $3 AND enabled
          ORDER BY created_at, id",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(event)
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Creates one managed MCP hook.
pub async fn create(tx: &mut TenantTx<'_>, new: NewAgentHook<'_>) -> Result<AgentHookRow> {
    let tenant_id = tx.tenant_id();
    let id = Uuid::new_v4();
    let changed = sqlx::query(
        "INSERT INTO agent_hooks
             (id, tenant_id, space_id, name, event, matcher, server_name, tool_name,
              input_template, timeout_secs, enabled, created_by_user_id)
         SELECT $1, $2, s.id, $4, $5, $6, $7, $8, $9, $10, $11, $12
           FROM spaces AS s
          WHERE s.tenant_id = $2 AND s.id = $3",
    )
    .bind(id)
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.name.trim())
    .bind(new.event)
    .bind(new.matcher.trim())
    .bind(new.server_name.trim())
    .bind(new.tool_name.trim())
    .bind(new.input_template)
    .bind(new.timeout_secs)
    .bind(new.enabled)
    .bind(new.created_by_user_id.into_inner())
    .execute(tx.conn())
    .await?
    .rows_affected();
    if changed == 0 {
        return Err(StoreError::not_found("space", new.space_id));
    }
    get(tx, id).await
}

/// Replaces one managed MCP hook.
pub async fn update(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    patch: UpdateAgentHook<'_>,
) -> Result<AgentHookRow> {
    let tenant_id = tx.tenant_id();
    let changed = sqlx::query(
        "UPDATE agent_hooks
            SET name = $3,
                event = $4,
                matcher = $5,
                server_name = $6,
                tool_name = $7,
                input_template = $8,
                timeout_secs = $9,
                enabled = $10,
                updated_at = now()
          WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id.into_inner())
    .bind(id)
    .bind(patch.name.trim())
    .bind(patch.event)
    .bind(patch.matcher.trim())
    .bind(patch.server_name.trim())
    .bind(patch.tool_name.trim())
    .bind(patch.input_template)
    .bind(patch.timeout_secs)
    .bind(patch.enabled)
    .execute(tx.conn())
    .await?
    .rows_affected();
    if changed == 0 {
        return Err(StoreError::not_found("agent_hook", id));
    }
    get(tx, id).await
}

/// Deletes one managed MCP hook.
pub async fn delete(tx: &mut TenantTx<'_>, id: Uuid) -> Result<()> {
    let tenant_id = tx.tenant_id();
    let changed = sqlx::query("DELETE FROM agent_hooks WHERE tenant_id = $1 AND id = $2")
        .bind(tenant_id.into_inner())
        .bind(id)
        .execute(tx.conn())
        .await?
        .rows_affected();
    if changed == 0 {
        return Err(StoreError::not_found("agent_hook", id));
    }
    Ok(())
}
