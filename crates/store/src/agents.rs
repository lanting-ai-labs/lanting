//! Repository for reusable agent definitions.

use lanting_types::{SpaceId, UserId};
use serde_json::Value;
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::{AgentId, AgentRow, AgentVersionRow};
use crate::tx::TenantTx;

/// Fields required to create an agent.
#[derive(Clone, Debug)]
pub struct NewAgent<'a> {
    /// Space of the agent.
    pub space_id: SpaceId,
    /// Short role label.
    pub role: &'a str,
    /// Unique name inside the space.
    pub name: &'a str,
    /// Public description.
    pub description: &'a str,
    /// System prompt.
    pub system_prompt: &'a str,
    /// Model.
    pub model: &'a str,
    /// Tool allowlist.
    pub tools: &'a [String],
    /// Skill allowlist.
    pub skills: &'a [String],
    /// Explicitly bound MCP servers.
    pub mcp_server_ids: &'a [Uuid],
    /// Budget JSON.
    pub budget: Option<Value>,
    /// Suggested prompts shown before the first message.
    pub conversation_starters: &'a [String],
    /// Knowledge collections the agent may search.
    pub knowledge_collection_ids: &'a [Uuid],
    /// Sealed HTTP Action definitions.
    pub actions: &'a Value,
    /// User creating the agent.
    pub created_by_user_id: UserId,
    /// `private` or `team`.
    pub visibility: &'a str,
}

/// Partial update of an agent definition.
#[derive(Clone, Debug, Default)]
pub struct AgentUpdate<'a> {
    /// New role label.
    pub role: Option<&'a str>,
    /// New name.
    pub name: Option<&'a str>,
    /// New public description.
    pub description: Option<&'a str>,
    /// New system prompt.
    pub system_prompt: Option<&'a str>,
    /// New model.
    pub model: Option<&'a str>,
    /// New tool allowlist.
    pub tools: Option<&'a [String]>,
    /// New skill allowlist.
    pub skills: Option<&'a [String]>,
    /// New MCP bindings.
    pub mcp_server_ids: Option<&'a [Uuid]>,
    /// New budget JSON.
    pub budget: Option<Value>,
    /// New conversation starters.
    pub conversation_starters: Option<&'a [String]>,
    /// New attached knowledge collections.
    pub knowledge_collection_ids: Option<&'a [Uuid]>,
    /// New sealed HTTP Action definitions.
    pub actions: Option<Value>,
    /// New enabled flag.
    pub enabled: Option<bool>,
    /// New `private` or `team` visibility.
    pub visibility: Option<&'a str>,
}

/// Creates an enabled agent.
pub async fn create(tx: &mut TenantTx<'_>, new: NewAgent<'_>) -> Result<AgentRow> {
    let id = AgentId::new(Uuid::new_v4());
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, AgentRow>(
        "INSERT INTO agents
             (id, tenant_id, space_id, role, name, description, system_prompt, model,
              tools, skills, mcp_server_ids, budget, conversation_starters,
              knowledge_collection_ids, actions, created_by_user_id, visibility)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11,
                 COALESCE($12, '{}'::jsonb), $13, $14, $15, $16, $17)
         RETURNING *",
    )
    .bind(id.into_inner())
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.role)
    .bind(new.name)
    .bind(new.description)
    .bind(new.system_prompt)
    .bind(new.model)
    .bind(new.tools)
    .bind(new.skills)
    .bind(new.mcp_server_ids)
    .bind(new.budget)
    .bind(new.conversation_starters)
    .bind(new.knowledge_collection_ids)
    .bind(new.actions)
    .bind(new.created_by_user_id.into_inner())
    .bind(new.visibility)
    .fetch_one(tx.conn())
    .await?;
    insert_version(tx, row.id, Some(new.created_by_user_id)).await?;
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

/// Lists team Agents plus the caller's private Agents.
pub async fn list_visible(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
) -> Result<Vec<AgentRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, AgentRow>(
        "SELECT *
           FROM agents
          WHERE tenant_id = $1
            AND space_id = $2
            AND (visibility = 'team' OR created_by_user_id = $3)
          ORDER BY created_at DESC, id",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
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
    updated_by: UserId,
) -> Result<AgentRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, AgentRow>(
        "UPDATE agents
            SET role = COALESCE($3, role),
                name = COALESCE($4, name),
                description = COALESCE($5, description),
                system_prompt = COALESCE($6, system_prompt),
                model = COALESCE($7, model),
                tools = COALESCE($8, tools),
                skills = COALESCE($9, skills),
                mcp_server_ids = COALESCE($10, mcp_server_ids),
                budget = COALESCE($11, budget),
                conversation_starters = COALESCE($12, conversation_starters),
                knowledge_collection_ids = COALESCE($13, knowledge_collection_ids),
                actions = COALESCE($14, actions),
                enabled = COALESCE($15, enabled),
                visibility = COALESCE($16, visibility),
                version = version + 1,
                updated_at = now()
          WHERE tenant_id = $1 AND space_id = $2 AND id = $17
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(patch.role)
    .bind(patch.name)
    .bind(patch.description)
    .bind(patch.system_prompt)
    .bind(patch.model)
    .bind(patch.tools)
    .bind(patch.skills)
    .bind(patch.mcp_server_ids)
    .bind(patch.budget)
    .bind(patch.conversation_starters)
    .bind(patch.knowledge_collection_ids)
    .bind(patch.actions)
    .bind(patch.enabled)
    .bind(patch.visibility)
    .bind(id.into_inner())
    .fetch_optional(tx.conn())
    .await?;
    let row = row.ok_or_else(|| StoreError::not_found("agent", id))?;
    insert_version(tx, id, Some(updated_by)).await?;
    Ok(row)
}

/// Lists immutable revisions of one agent, newest first.
pub async fn list_versions(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    agent_id: AgentId,
) -> Result<Vec<AgentVersionRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, AgentVersionRow>(
        "SELECT *
           FROM agent_versions
          WHERE tenant_id = $1 AND space_id = $2 AND agent_id = $3
          ORDER BY version DESC",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(agent_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Loads one immutable revision of an agent.
pub async fn get_version(
    tx: &mut TenantTx<'_>,
    agent_id: AgentId,
    version: i32,
) -> Result<AgentVersionRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, AgentVersionRow>(
        "SELECT *
           FROM agent_versions
          WHERE tenant_id = $1 AND agent_id = $2 AND version = $3",
    )
    .bind(tenant_id.into_inner())
    .bind(agent_id.into_inner())
    .bind(version)
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("agent_version", version))
}

async fn insert_version(
    tx: &mut TenantTx<'_>,
    agent_id: AgentId,
    created_by_user_id: Option<UserId>,
) -> Result<()> {
    let tenant_id = tx.tenant_id();
    sqlx::query(
        "INSERT INTO agent_versions
             (tenant_id, space_id, agent_id, version, name, role, description,
              system_prompt, model, tools, skills, mcp_server_ids, budget,
              conversation_starters, knowledge_collection_ids, actions, visibility,
              created_by_user_id, created_at)
         SELECT tenant_id, space_id, id, version, name, role, description,
                system_prompt, model, tools, skills, mcp_server_ids, budget,
                conversation_starters, knowledge_collection_ids, actions, visibility,
                $3, updated_at
           FROM agents
          WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id.into_inner())
    .bind(agent_id.into_inner())
    .bind(created_by_user_id.map(UserId::into_inner))
    .execute(tx.conn())
    .await?;
    Ok(())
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
