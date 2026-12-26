//! Repository for user-visible long-term memories.

use lanting_types::{ProjectId, SpaceId, UserId};
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::{MemoryId, MemoryRow, MemoryScope};
use crate::tx::TenantTx;

/// Fields required to create a memory.
#[derive(Clone, Debug)]
pub struct NewMemory {
    /// Space of the memory.
    pub space_id: SpaceId,
    /// Project scope.
    pub project_id: Option<ProjectId>,
    /// User scope.
    pub user_id: Option<UserId>,
    /// Scope.
    pub scope: MemoryScope,
    /// Memory text.
    pub content: String,
    /// Pinned flag.
    pub pinned: bool,
}

/// Creates one memory.
pub async fn create(tx: &mut TenantTx<'_>, new: NewMemory) -> Result<MemoryRow> {
    let id = MemoryId::new(Uuid::new_v4());
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, MemoryRow>(
        "INSERT INTO memories
             (id, tenant_id, space_id, project_id, user_id, scope, content, pinned)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         RETURNING *",
    )
    .bind(id.into_inner())
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.project_id.map(ProjectId::into_inner))
    .bind(new.user_id.map(UserId::into_inner))
    .bind(new.scope.as_db())
    .bind(new.content)
    .bind(new.pinned)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Lists memories of a space, pinned first.
pub async fn list(tx: &mut TenantTx<'_>, space_id: SpaceId) -> Result<Vec<MemoryRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, MemoryRow>(
        "SELECT * FROM memories
          WHERE tenant_id = $1 AND space_id = $2
          ORDER BY pinned DESC, updated_at DESC, id
          LIMIT 200",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Updates one memory's content and pinned flag.
pub async fn update(
    tx: &mut TenantTx<'_>,
    id: MemoryId,
    content: Option<&str>,
    pinned: Option<bool>,
) -> Result<MemoryRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, MemoryRow>(
        "UPDATE memories
            SET content = COALESCE($3, content),
                pinned = COALESCE($4, pinned),
                updated_at = now()
          WHERE tenant_id = $1 AND id = $2
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(id.into_inner())
    .bind(content)
    .bind(pinned)
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("memory", id))
}

/// Deletes one memory.
pub async fn delete(tx: &mut TenantTx<'_>, id: MemoryId) -> Result<()> {
    let tenant_id = tx.tenant_id();
    let deleted = sqlx::query("DELETE FROM memories WHERE tenant_id = $1 AND id = $2")
        .bind(tenant_id.into_inner())
        .bind(id.into_inner())
        .execute(tx.conn())
        .await?
        .rows_affected();
    if deleted == 0 {
        return Err(StoreError::not_found("memory", id));
    }
    Ok(())
}

/// Returns pinned/recent memory text for prompt injection.
pub async fn recall(tx: &mut TenantTx<'_>, space_id: SpaceId, limit: i64) -> Result<Vec<String>> {
    let tenant_id = tx.tenant_id();
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT content FROM memories
          WHERE tenant_id = $1 AND space_id = $2
          ORDER BY pinned DESC, updated_at DESC, id
          LIMIT $3",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(limit.clamp(1, 50))
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}
