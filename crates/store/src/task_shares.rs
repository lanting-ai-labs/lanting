//! Revocable public links for sharing scheduled task templates.

use chrono::{DateTime, Utc};
use lanting_types::{SpaceId, UserId};
use uuid::Uuid;

use crate::Store;
use crate::error::{Result, StoreError};
use crate::models::{ScheduledTaskRow, TaskShareRow};
use crate::tasks;
use crate::tx::TenantTx;

/// Fields required to create a task share link.
#[derive(Clone, Debug)]
pub struct NewTaskShare<'a> {
    /// Space containing the task.
    pub space_id: SpaceId,
    /// Task to share.
    pub task_id: Uuid,
    /// User creating the link.
    pub created_by_user_id: Option<UserId>,
    /// SHA-256 hex digest of the public token.
    pub token_hash: &'a str,
    /// Optional expiry.
    pub expires_at: Option<DateTime<Utc>>,
}

/// Creates a share link after confirming the task belongs to the space.
pub async fn create(tx: &mut TenantTx<'_>, new: NewTaskShare<'_>) -> Result<TaskShareRow> {
    let task = tasks::get(tx, new.task_id).await?;
    if task.space_id != new.space_id {
        return Err(StoreError::not_found("scheduled_task", new.task_id));
    }
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, TaskShareRow>(
        "INSERT INTO task_shares
             (id, tenant_id, space_id, task_id, created_by_user_id, token_hash, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         RETURNING *",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.task_id)
    .bind(new.created_by_user_id.map(UserId::into_inner))
    .bind(new.token_hash)
    .bind(new.expires_at)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Lists share metadata for one task, newest first.
pub async fn list_for_task(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    task_id: Uuid,
) -> Result<Vec<TaskShareRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, TaskShareRow>(
        "SELECT *
           FROM task_shares
          WHERE tenant_id = $1 AND space_id = $2 AND task_id = $3
          ORDER BY created_at DESC, id",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(task_id)
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Revokes one task share link; repeated revocation is idempotent.
pub async fn revoke(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    share_id: Uuid,
) -> Result<TaskShareRow> {
    let tenant_id = tx.tenant_id();
    let share = sqlx::query_as::<_, TaskShareRow>(
        "SELECT *
           FROM task_shares
          WHERE tenant_id = $1 AND space_id = $2 AND id = $3",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(share_id)
    .fetch_optional(tx.conn())
    .await?
    .ok_or_else(|| StoreError::not_found("task_share", share_id))?;
    let task = tasks::get(tx, share.task_id).await?;
    if task.space_id != space_id {
        return Err(StoreError::not_found("task_share", share_id));
    }
    let row = sqlx::query_as::<_, TaskShareRow>(
        "UPDATE task_shares
            SET revoked_at = COALESCE(revoked_at, now())
          WHERE tenant_id = $1 AND space_id = $2 AND id = $3
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(share_id)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Loads the task behind a share in the source tenant.
pub async fn snapshot(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    task_id: Uuid,
) -> Result<Option<ScheduledTaskRow>> {
    match tasks::get(tx, task_id).await {
        Ok(task) if task.space_id == space_id => Ok(Some(task)),
        Ok(_) => Ok(None),
        Err(error) if error.is_not_found() => Ok(None),
        Err(error) => Err(error),
    }
}

impl Store {
    /// Resolves an active task share by token hash.
    pub async fn lookup_task_share(&self, token_hash: &str) -> Result<Option<TaskShareRow>> {
        let row = sqlx::query_as::<_, TaskShareRow>(
            "SELECT *
               FROM task_shares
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
