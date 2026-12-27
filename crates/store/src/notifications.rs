//! In-app notifications.

use lanting_types::{SpaceId, UserId};
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::NotificationRow;
use crate::tx::TenantTx;

/// Fields required to create one notification.
#[derive(Clone, Debug)]
pub struct NewNotification<'a> {
    /// Space of the notification.
    pub space_id: SpaceId,
    /// Recipient user.
    pub user_id: UserId,
    /// Notification kind.
    pub kind: &'a str,
    /// Short title.
    pub title: &'a str,
    /// Body text.
    pub body: &'a str,
    /// Optional client link.
    pub link: Option<&'a str>,
}

/// Creates one notification.
pub async fn create(tx: &mut TenantTx<'_>, new: NewNotification<'_>) -> Result<NotificationRow> {
    let id = Uuid::new_v4();
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, NotificationRow>(
        "INSERT INTO notifications
             (id, tenant_id, space_id, user_id, kind, title, body, link)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         RETURNING *",
    )
    .bind(id)
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.user_id.into_inner())
    .bind(new.kind)
    .bind(new.title)
    .bind(new.body)
    .bind(new.link)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Lists notifications for one user, newest first.
pub async fn list_for_user(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
    limit: i64,
) -> Result<Vec<NotificationRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, NotificationRow>(
        "SELECT * FROM notifications
          WHERE tenant_id = $1 AND space_id = $2 AND user_id = $3
          ORDER BY created_at DESC, id DESC
          LIMIT $4",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .bind(limit.clamp(1, 200))
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Marks one notification read, keeping the first read timestamp.
pub async fn mark_read(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
    id: Uuid,
) -> Result<NotificationRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, NotificationRow>(
        "UPDATE notifications
            SET read_at = COALESCE(read_at, now())
          WHERE tenant_id = $1 AND space_id = $2 AND user_id = $3 AND id = $4
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("notification", id))
}

/// Marks every unread notification of one user read.
pub async fn mark_all_read(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
) -> Result<u64> {
    let tenant_id = tx.tenant_id();
    let changed = sqlx::query(
        "UPDATE notifications
            SET read_at = now()
          WHERE tenant_id = $1
            AND space_id = $2
            AND user_id = $3
            AND read_at IS NULL",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .execute(tx.conn())
    .await?
    .rows_affected();
    Ok(changed)
}
