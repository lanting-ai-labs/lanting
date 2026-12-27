//! Per-user thumbs up/down feedback for chat messages.

use lanting_types::{MessageId, SessionId, SpaceId, UserId};

use crate::error::{Result, StoreError};
use crate::models::MessageFeedbackRow;
use crate::tx::TenantTx;

/// Creates or replaces one user's rating of a message.
pub async fn set(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    message_id: MessageId,
    user_id: UserId,
    rating: i16,
    reason: &str,
) -> Result<MessageFeedbackRow> {
    if !matches!(rating, -1 | 1) {
        return Err(StoreError::Conflict(
            "feedback rating must be 1 or -1".to_owned(),
        ));
    }
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, MessageFeedbackRow>(
        "INSERT INTO message_feedback
             (tenant_id, space_id, message_id, user_id, rating, reason)
         SELECT $1, m.space_id, m.id, $4, $5, $6
           FROM messages AS m
          WHERE m.tenant_id = $1 AND m.space_id = $2 AND m.id = $3
         ON CONFLICT (tenant_id, message_id, user_id) DO UPDATE
            SET rating = EXCLUDED.rating,
                reason = EXCLUDED.reason,
                updated_at = now()
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(message_id.into_inner())
    .bind(user_id.into_inner())
    .bind(rating)
    .bind(reason)
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("message", message_id))
}

/// Removes one user's rating from a message.
pub async fn clear(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    message_id: MessageId,
    user_id: UserId,
) -> Result<()> {
    let tenant_id = tx.tenant_id();
    let deleted = sqlx::query(
        "DELETE FROM message_feedback
          WHERE tenant_id = $1
            AND space_id = $2
            AND message_id = $3
            AND user_id = $4",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(message_id.into_inner())
    .bind(user_id.into_inner())
    .execute(tx.conn())
    .await?
    .rows_affected();
    if deleted == 0 {
        // Clearing an absent rating is idempotent, but the message itself must
        // still exist in the caller's space.
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                 SELECT 1 FROM messages
                  WHERE tenant_id = $1 AND space_id = $2 AND id = $3
             )",
        )
        .bind(tenant_id.into_inner())
        .bind(space_id.into_inner())
        .bind(message_id.into_inner())
        .fetch_one(tx.conn())
        .await?;
        if !exists {
            return Err(StoreError::not_found("message", message_id));
        }
    }
    Ok(())
}

/// Lists the caller's ratings for messages in one session.
pub async fn list_for_session(
    tx: &mut TenantTx<'_>,
    session_id: SessionId,
    user_id: UserId,
) -> Result<Vec<MessageFeedbackRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, MessageFeedbackRow>(
        "SELECT f.*
           FROM message_feedback AS f
           JOIN messages AS m
             ON m.tenant_id = f.tenant_id
            AND m.id = f.message_id
          WHERE f.tenant_id = $1
            AND f.user_id = $2
            AND m.session_id = $3
          ORDER BY f.updated_at, f.message_id",
    )
    .bind(tenant_id.into_inner())
    .bind(user_id.into_inner())
    .bind(session_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}
