//! Collaborative comments on canvas artifacts.

use lanting_types::{SpaceId, UserId};
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::ArtifactCommentRow;
use crate::tx::TenantTx;

/// Lists comments of one artifact in chronological order.
pub async fn list(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    artifact_id: Uuid,
) -> Result<Vec<ArtifactCommentRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, ArtifactCommentRow>(
        "SELECT *
           FROM artifact_comments
          WHERE tenant_id = $1 AND space_id = $2 AND artifact_id = $3
          ORDER BY created_at ASC, id",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(artifact_id)
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Adds one comment after verifying the artifact belongs to the space.
pub async fn create(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    artifact_id: Uuid,
    user_id: UserId,
    body: &str,
) -> Result<ArtifactCommentRow> {
    let tenant_id = tx.tenant_id();
    let id = Uuid::new_v4();
    let row = sqlx::query_as::<_, ArtifactCommentRow>(
        "INSERT INTO artifact_comments
             (id, tenant_id, space_id, artifact_id, user_id, body)
         SELECT $1, $2, a.space_id, a.id, $5, $6
           FROM artifacts AS a
          WHERE a.tenant_id = $2
            AND a.space_id = $3
            AND a.id = $4
         RETURNING *",
    )
    .bind(id)
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(artifact_id)
    .bind(user_id.into_inner())
    .bind(body)
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("artifact", artifact_id))
}

/// Resolves or reopens one comment.
pub async fn set_resolved(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    artifact_id: Uuid,
    comment_id: Uuid,
    resolved: bool,
    user_id: UserId,
) -> Result<ArtifactCommentRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, ArtifactCommentRow>(
        "UPDATE artifact_comments
            SET resolved_at = CASE WHEN $5 THEN now() ELSE NULL END,
                resolved_by_user_id = CASE WHEN $5 THEN $6 ELSE NULL END,
                updated_at = now()
          WHERE tenant_id = $1
            AND space_id = $2
            AND artifact_id = $3
            AND id = $4
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(artifact_id)
    .bind(comment_id)
    .bind(resolved)
    .bind(user_id.into_inner())
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("artifact_comment", comment_id))
}

/// Deletes one comment.
pub async fn delete(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    artifact_id: Uuid,
    comment_id: Uuid,
) -> Result<()> {
    let tenant_id = tx.tenant_id();
    let changed = sqlx::query(
        "DELETE FROM artifact_comments
          WHERE tenant_id = $1
            AND space_id = $2
            AND artifact_id = $3
            AND id = $4",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(artifact_id)
    .bind(comment_id)
    .execute(tx.conn())
    .await?
    .rows_affected();
    if changed == 0 {
        return Err(StoreError::not_found("artifact_comment", comment_id));
    }
    Ok(())
}
