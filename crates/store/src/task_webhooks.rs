//! Revocable bearer webhooks that trigger scheduled tasks.
//!
//! The plaintext token is never stored. Callers hash it with SHA-256 and pass
//! the hex digest here. The global lookup resolves an unrevoked webhook before
//! a tenant is known; every management query still filters by `tenant_id`.

use lanting_types::{SpaceId, UserId};
use uuid::Uuid;

use crate::Store;
use crate::error::{Result, StoreError};
use crate::models::TaskWebhookRow;
use crate::tasks;
use crate::tx::TenantTx;

/// Fields required to create or rotate a task webhook.
#[derive(Clone, Debug)]
pub struct NewTaskWebhook<'a> {
    /// Space containing the task.
    pub space_id: SpaceId,
    /// Task to trigger.
    pub task_id: Uuid,
    /// User creating the webhook.
    pub created_by_user_id: Option<UserId>,
    /// SHA-256 hex digest of the bearer token.
    pub token_hash: &'a str,
}

/// Creates a new active webhook, revoking any previous one for the task.
pub async fn create_or_rotate(
    tx: &mut TenantTx<'_>,
    new: NewTaskWebhook<'_>,
) -> Result<TaskWebhookRow> {
    let task = tasks::get(tx, new.task_id).await?;
    if task.space_id != new.space_id {
        return Err(StoreError::not_found("scheduled_task", new.task_id));
    }
    let tenant_id = tx.tenant_id();
    sqlx::query(
        "UPDATE task_webhooks
            SET revoked_at = COALESCE(revoked_at, now())
          WHERE tenant_id = $1
            AND space_id = $2
            AND task_id = $3
            AND revoked_at IS NULL",
    )
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.task_id)
    .execute(tx.conn())
    .await?;

    let row = sqlx::query_as::<_, TaskWebhookRow>(
        "INSERT INTO task_webhooks
             (id, tenant_id, space_id, task_id, created_by_user_id, token_hash)
         VALUES ($1, $2, $3, $4, $5, $6)
         RETURNING *",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.task_id)
    .bind(new.created_by_user_id.map(UserId::into_inner))
    .bind(new.token_hash)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Loads the active webhook of one task.
pub async fn get_active(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    task_id: Uuid,
) -> Result<Option<TaskWebhookRow>> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, TaskWebhookRow>(
        "SELECT *
           FROM task_webhooks
          WHERE tenant_id = $1
            AND space_id = $2
            AND task_id = $3
            AND revoked_at IS NULL",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(task_id)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row)
}

/// Lists every active webhook in one space.
pub async fn list_active_for_space(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
) -> Result<Vec<TaskWebhookRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, TaskWebhookRow>(
        "SELECT *
           FROM task_webhooks
          WHERE tenant_id = $1
            AND space_id = $2
            AND revoked_at IS NULL
          ORDER BY created_at DESC, id",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Revokes the active webhook of one task, if any.
pub async fn revoke(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    task_id: Uuid,
) -> Result<Option<TaskWebhookRow>> {
    let task = tasks::get(tx, task_id).await?;
    if task.space_id != space_id {
        return Err(StoreError::not_found("scheduled_task", task_id));
    }
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, TaskWebhookRow>(
        "UPDATE task_webhooks
            SET revoked_at = COALESCE(revoked_at, now())
          WHERE tenant_id = $1
            AND space_id = $2
            AND task_id = $3
            AND revoked_at IS NULL
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(task_id)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row)
}

/// Records one accepted webhook trigger.
pub async fn record_trigger(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    at: chrono::DateTime<chrono::Utc>,
) -> Result<()> {
    let tenant_id = tx.tenant_id();
    sqlx::query(
        "UPDATE task_webhooks
            SET last_triggered_at = $3
          WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id.into_inner())
    .bind(id)
    .bind(at)
    .execute(tx.conn())
    .await?;
    Ok(())
}

impl Store {
    /// Resolves an active task webhook by token hash.
    pub async fn lookup_task_webhook(&self, token_hash: &str) -> Result<Option<TaskWebhookRow>> {
        let row = sqlx::query_as::<_, TaskWebhookRow>(
            "SELECT *
               FROM task_webhooks
              WHERE token_hash = $1
                AND revoked_at IS NULL",
        )
        .bind(token_hash)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row)
    }
}
