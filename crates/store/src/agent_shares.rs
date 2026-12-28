//! Revocable public links for Agent sharing and installation.

use chrono::{DateTime, Utc};
use lanting_types::{SpaceId, UserId};
use uuid::Uuid;

use crate::Store;
use crate::error::{Result, StoreError};
use crate::models::{AgentId, AgentShareRow};
use crate::tx::TenantTx;

/// Fields required to create an Agent share link.
#[derive(Clone, Debug)]
pub struct NewAgentShare<'a> {
    /// Space containing the Agent.
    pub space_id: SpaceId,
    /// Agent to share.
    pub agent_id: AgentId,
    /// User creating the link.
    pub created_by_user_id: Option<UserId>,
    /// SHA-256 hex digest of the public token.
    pub token_hash: &'a str,
    /// Optional expiry.
    pub expires_at: Option<DateTime<Utc>>,
}

/// Creates a share link after confirming the Agent belongs to the space.
pub async fn create(tx: &mut TenantTx<'_>, new: NewAgentShare<'_>) -> Result<AgentShareRow> {
    let tenant_id = tx.tenant_id();
    let exists = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (
             SELECT 1
               FROM agents
              WHERE tenant_id = $1 AND space_id = $2 AND id = $3
         )",
    )
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.agent_id.into_inner())
    .fetch_one(tx.conn())
    .await?;
    if !exists {
        return Err(StoreError::not_found("agent", new.agent_id));
    }
    let row = sqlx::query_as::<_, AgentShareRow>(
        "INSERT INTO agent_shares
             (id, tenant_id, space_id, agent_id, created_by_user_id, token_hash, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         RETURNING *",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.agent_id.into_inner())
    .bind(new.created_by_user_id.map(UserId::into_inner))
    .bind(new.token_hash)
    .bind(new.expires_at)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Lists share metadata for one Agent, newest first.
pub async fn list_for_agent(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    agent_id: AgentId,
) -> Result<Vec<AgentShareRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, AgentShareRow>(
        "SELECT *
           FROM agent_shares
          WHERE tenant_id = $1 AND space_id = $2 AND agent_id = $3
          ORDER BY created_at DESC, id",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(agent_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Revokes one share link; repeated revocation is idempotent.
pub async fn revoke(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    share_id: Uuid,
) -> Result<AgentShareRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, AgentShareRow>(
        "UPDATE agent_shares
            SET revoked_at = COALESCE(revoked_at, now())
          WHERE tenant_id = $1 AND space_id = $2 AND id = $3
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(share_id)
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("agent_share", share_id))
}

impl Store {
    /// Resolves an active public Agent share by token hash.
    pub async fn lookup_agent_share(&self, token_hash: &str) -> Result<Option<AgentShareRow>> {
        let row = sqlx::query_as::<_, AgentShareRow>(
            "SELECT *
               FROM agent_shares
              WHERE token_hash = $1
                AND revoked_at IS NULL
                AND (expires_at IS NULL OR expires_at > now())",
        )
        .bind(token_hash)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row)
    }
}
