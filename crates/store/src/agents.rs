//! Repository for reusable agent definitions.

use lanting_types::SpaceId;
use serde_json::Value;
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::{AgentId, AgentRow};
use crate::tx::TenantTx;

/// Fields required to create an agent.
#[derive(Clone, Debug)]
pub struct NewAgent<'a> {
    /// Space of the agent.
    pub space_id: SpaceId,
    /// Unique name inside the space.
    pub name: &'a str,
    /// System prompt.
    pub system_prompt: &'a str,
    /// Model.
    pub model: &'a str,
    /// Tool allowlist.
    pub tools: &'a [String],
    /// Skill allowlist.
    pub skills: &'a [String],
    /// Budget JSON.
    pub budget: Option<Value>,
}

/// Partial update of an agent definition.
#[derive(Clone, Debug, Default)]
pub struct AgentUpdate<'a> {
    /// New name.
    pub name: Option<&'a str>,
    /// New system prompt.
    pub system_prompt: Option<&'a str>,
    /// New model.
    pub model: Option<&'a str>,
    /// New tool allowlist.
    pub tools: Option<&'a [String]>,
    /// New skill allowlist.
    pub skills: Option<&'a [String]>,
    /// New budget JSON.
    pub budget: Option<Value>,
    /// New enabled flag.
    pub enabled: Option<bool>,
}

/// Creates an enabled agent.
pub async fn create(tx: &mut TenantTx<'_>, new: NewAgent<'_>) -> Result<AgentRow> {
    let id = AgentId::new(Uuid::new_v4());
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, AgentRow>(
        "INSERT INTO agents
             (id, tenant_id, space_id, name, system_prompt, model, tools, skills, budget)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, COALESCE($9, '{}'::jsonb))
         RETURNING *",
    )
    .bind(id.into_inner())
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.name)
    .bind(new.system_prompt)
    .bind(new.model)
    .bind(new.tools)
    .bind(new.skills)
    .bind(new.budget)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Lists agents of a space, newest first.
pub async fn list(tx: &mut TenantTx<'_>, space_id: SpaceId) -> Result<Vec<AgentRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, AgentRow>(
        "SELECT * FROM agents
          WHERE tenant_id = $1 AND space_id = $2
          ORDER BY created_at DESC, id",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Loads one enabled agent by name.
pub async fn find_enabled_by_name(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    name: &str,
) -> Result<AgentRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, AgentRow>(
        "SELECT * FROM agents
          WHERE tenant_id = $1 AND space_id = $2 AND name = $3 AND enabled",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(name)
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("agent", name))
}

/// Loads one agent by id inside the current tenant.
pub async fn get(tx: &mut TenantTx<'_>, id: crate::models::AgentId) -> Result<AgentRow> {
    let tenant_id = tx.tenant_id();
    let row =
        sqlx::query_as::<_, AgentRow>("SELECT * FROM agents WHERE tenant_id = $1 AND id = $2")
            .bind(tenant_id.into_inner())
            .bind(id.into_inner())
            .fetch_optional(tx.conn())
            .await?;
    row.ok_or_else(|| StoreError::not_found("agent", id))
}

/// Applies a partial update to an agent in one space.
pub async fn update(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    id: AgentId,
    patch: AgentUpdate<'_>,
) -> Result<AgentRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, AgentRow>(
        "UPDATE agents
            SET name = COALESCE($3, name),
                system_prompt = COALESCE($4, system_prompt),
                model = COALESCE($5, model),
                tools = COALESCE($6, tools),
                skills = COALESCE($7, skills),
                budget = COALESCE($8, budget),
                enabled = COALESCE($9, enabled),
                updated_at = now()
          WHERE tenant_id = $1 AND space_id = $2 AND id = $10
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(patch.name)
    .bind(patch.system_prompt)
    .bind(patch.model)
    .bind(patch.tools)
    .bind(patch.skills)
    .bind(patch.budget)
    .bind(patch.enabled)
    .bind(id.into_inner())
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("agent", id))
}

/// Deletes one agent.
pub async fn delete(tx: &mut TenantTx<'_>, space_id: SpaceId, id: AgentId) -> Result<()> {
    let tenant_id = tx.tenant_id();
    let deleted =
        sqlx::query("DELETE FROM agents WHERE tenant_id = $1 AND space_id = $2 AND id = $3")
            .bind(tenant_id.into_inner())
            .bind(space_id.into_inner())
            .bind(id.into_inner())
            .execute(tx.conn())
            .await?
            .rows_affected();
    if deleted == 0 {
        return Err(StoreError::not_found("agent", id));
    }
    Ok(())
}
