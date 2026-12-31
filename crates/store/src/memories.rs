//! Repository for user-visible long-term memories.

use lanting_types::{MessageId, ProjectId, SessionId, SpaceId, UserId};
use uuid::Uuid;

use crate::chunks::vector_literal;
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
    /// Conversation that produced the memory.
    pub source_session_id: Option<SessionId>,
    /// Message that produced the memory.
    pub source_message_id: Option<MessageId>,
}

/// Creates one memory.
pub async fn create(tx: &mut TenantTx<'_>, new: NewMemory) -> Result<MemoryRow> {
    create_with_embedding(tx, new, None).await
}

/// Creates one memory with an optional dense embedding.
pub async fn create_with_embedding(
    tx: &mut TenantTx<'_>,
    new: NewMemory,
    embedding: Option<&[f32]>,
) -> Result<MemoryRow> {
    let id = MemoryId::new(Uuid::new_v4());
    let tenant_id = tx.tenant_id();
    let vector = embedding.map(vector_literal);
    let row = sqlx::query_as::<_, MemoryRow>(
        "INSERT INTO memories
             (id, tenant_id, space_id, project_id, user_id, scope, content, pinned,
              source_session_id, source_message_id, embedding)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11::vector)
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
    .bind(new.source_session_id.map(SessionId::into_inner))
    .bind(new.source_message_id.map(MessageId::into_inner))
    .bind(vector)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Inserts an extracted memory unless the exact text already exists.
///
/// Runs with a user save a private user-scoped memory. Service runs without a
/// user retain the legacy shared-space behavior.
pub async fn create_extracted(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: Option<UserId>,
    source_session_id: Option<SessionId>,
    source_message_id: Option<MessageId>,
    content: &str,
    embedding: Option<&[f32]>,
) -> Result<Option<MemoryRow>> {
    let id = MemoryId::new(Uuid::new_v4());
    let tenant_id = tx.tenant_id();
    let vector = embedding.map(vector_literal);
    let scope = if user_id.is_some() { "user" } else { "space" };
    let row = sqlx::query_as::<_, MemoryRow>(
        "INSERT INTO memories
             (id, tenant_id, space_id, user_id, scope, content,
              source_session_id, source_message_id, embedding)
         SELECT $1, $2, $3, $4::uuid, $5, $6, $7, $8, $9::vector
          WHERE NOT EXISTS (
                SELECT 1 FROM memories
                 WHERE tenant_id = $2
                   AND space_id = $3
                   AND scope = $5
                   AND user_id IS NOT DISTINCT FROM $4::uuid
                   AND content = $6
          )
         RETURNING *",
    )
    .bind(id.into_inner())
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.map(UserId::into_inner))
    .bind(scope)
    .bind(content)
    .bind(source_session_id.map(SessionId::into_inner))
    .bind(source_message_id.map(MessageId::into_inner))
    .bind(vector)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row)
}

/// Lists memories whose vector was invalidated by an embedding-model change.
pub async fn list_missing_embeddings(tx: &mut TenantTx<'_>, limit: i64) -> Result<Vec<MemoryRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, MemoryRow>(
        "SELECT *
           FROM memories
          WHERE tenant_id = $1 AND embedding IS NULL
          ORDER BY updated_at, id
          LIMIT $2",
    )
    .bind(tenant_id.into_inner())
    .bind(limit.clamp(1, 64))
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Stores a rebuilt embedding for one memory.
pub async fn set_embedding(
    tx: &mut TenantTx<'_>,
    memory_id: MemoryId,
    embedding: &[f32],
) -> Result<()> {
    let tenant_id = tx.tenant_id();
    let vector = vector_literal(embedding);
    sqlx::query(
        "UPDATE memories
            SET embedding = $3::vector, updated_at = now()
          WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id.into_inner())
    .bind(memory_id.into_inner())
    .bind(vector)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Lists memories visible to one user, pinned first.
pub async fn list_for_user(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
) -> Result<Vec<MemoryRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, MemoryRow>(
        "SELECT * FROM memories
          WHERE tenant_id = $1
            AND space_id = $2
            AND (scope <> 'user' OR user_id = $3)
          ORDER BY pinned DESC, updated_at DESC, id
          LIMIT 200",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Updates one memory visible to the caller.
pub async fn update(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
    id: MemoryId,
    content: Option<&str>,
    pinned: Option<bool>,
) -> Result<MemoryRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, MemoryRow>(
        "UPDATE memories
            SET content = COALESCE($5, content),
                pinned = COALESCE($6, pinned),
                updated_at = now()
          WHERE tenant_id = $1
            AND space_id = $2
            AND id = $3
            AND (scope <> 'user' OR user_id = $4)
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(id.into_inner())
    .bind(user_id.into_inner())
    .bind(content)
    .bind(pinned)
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("memory", id))
}

/// Deletes one memory visible to the caller.
pub async fn delete(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
    id: MemoryId,
) -> Result<()> {
    let tenant_id = tx.tenant_id();
    let deleted = sqlx::query(
        "DELETE FROM memories
          WHERE tenant_id = $1
            AND space_id = $2
            AND id = $3
            AND (scope <> 'user' OR user_id = $4)",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(id.into_inner())
    .bind(user_id.into_inner())
    .execute(tx.conn())
    .await?
    .rows_affected();
    if deleted == 0 {
        return Err(StoreError::not_found("memory", id));
    }
    Ok(())
}

/// Returns pinned/recent memory text visible to one user.
pub async fn recall(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: Option<UserId>,
    limit: i64,
) -> Result<Vec<String>> {
    let tenant_id = tx.tenant_id();
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT content FROM memories
          WHERE tenant_id = $1
            AND space_id = $2
            AND (
                scope <> 'user'
                OR ($4::uuid IS NOT NULL AND user_id = $4::uuid)
            )
          ORDER BY pinned DESC, updated_at DESC, id
          LIMIT $3",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(limit.clamp(1, 50))
    .bind(user_id.map(UserId::into_inner))
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Recalls pinned and semantically nearest memories for a user query.
///
/// When the query embedding is unavailable, this degrades to the pinned/recent
/// order of [`recall`] instead of failing the run.
pub async fn recall_for_query(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: Option<UserId>,
    query_embedding: Option<&[f32]>,
    limit: i64,
) -> Result<Vec<String>> {
    let Some(embedding) = query_embedding else {
        return recall(tx, space_id, user_id, limit).await;
    };
    let tenant_id = tx.tenant_id();
    let vector = vector_literal(embedding);
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT content FROM memories
          WHERE tenant_id = $1
            AND space_id = $2
            AND (
                scope <> 'user'
                OR ($4::uuid IS NOT NULL AND user_id = $4::uuid)
            )
          ORDER BY pinned DESC,
                   CASE WHEN embedding IS NULL THEN 1 ELSE 0 END,
                   embedding <=> $3::vector,
                   updated_at DESC,
                   id
          LIMIT $5",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(vector)
    .bind(user_id.map(UserId::into_inner))
    .bind(limit.clamp(1, 50))
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}
