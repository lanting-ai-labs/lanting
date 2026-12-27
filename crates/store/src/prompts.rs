//! Per-user saved prompts (the prompt library).

use lanting_types::{SpaceId, UserId};
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::PromptTemplateRow;
use crate::tx::TenantTx;

/// Lists the prompts owned by `user_id` in one space, newest first.
pub async fn list(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
) -> Result<Vec<PromptTemplateRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, PromptTemplateRow>(
        "SELECT * FROM prompt_templates
          WHERE tenant_id = $1 AND space_id = $2 AND user_id = $3
          ORDER BY updated_at DESC, id",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Creates a prompt owned by `user_id`.
pub async fn create(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
    title: &str,
    body: &str,
) -> Result<PromptTemplateRow> {
    let tenant_id = tx.tenant_id();
    let id = Uuid::new_v4();
    let row = sqlx::query_as::<_, PromptTemplateRow>(
        "INSERT INTO prompt_templates (id, tenant_id, space_id, user_id, title, body)
         VALUES ($1, $2, $3, $4, $5, $6)
         RETURNING *",
    )
    .bind(id)
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .bind(title)
    .bind(body)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Updates one prompt owned by `user_id`.
pub async fn update(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
    id: Uuid,
    title: Option<&str>,
    body: Option<&str>,
) -> Result<PromptTemplateRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, PromptTemplateRow>(
        "UPDATE prompt_templates
            SET title = COALESCE($5, title),
                body = COALESCE($6, body),
                updated_at = now()
          WHERE tenant_id = $1 AND space_id = $2 AND user_id = $3 AND id = $4
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .bind(id)
    .bind(title)
    .bind(body)
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("prompt", id))
}

/// Deletes one prompt owned by `user_id`.
pub async fn delete(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
    id: Uuid,
) -> Result<()> {
    let tenant_id = tx.tenant_id();
    let deleted = sqlx::query(
        "DELETE FROM prompt_templates
          WHERE tenant_id = $1 AND space_id = $2 AND user_id = $3 AND id = $4",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .bind(id)
    .execute(tx.conn())
    .await?
    .rows_affected();
    if deleted == 0 {
        return Err(StoreError::not_found("prompt", id));
    }
    Ok(())
}
