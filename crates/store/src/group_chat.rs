//! Group-chat read cursors.
//!
//! A cursor records the newest message a participant has read. Writes are
//! monotonic: older messages never move the cursor backwards.

use chrono::{DateTime, Utc};
use lanting_types::{MessageId, SessionId, UserId};
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::tx::TenantTx;

/// One participant's latest read position in a group conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionReadCursor {
    /// Participant whose read position is recorded.
    pub user_id: UserId,
    /// Newest message read by the participant.
    pub last_read_message_id: MessageId,
    /// Time the read position was first recorded or last advanced.
    pub read_at: DateTime<Utc>,
}

/// Advances one participant's read position without moving it backwards.
///
/// The user must be a participant of `session_id` and `message_id` must belong
/// to that same session. A missing session, participant or message yields
/// [`StoreError::NotFound`]. Reading the current or an older message is
/// idempotent and returns the existing cursor unchanged.
pub async fn mark_read(
    tx: &mut TenantTx<'_>,
    session_id: SessionId,
    user_id: UserId,
    message_id: MessageId,
) -> Result<SessionReadCursor> {
    let tenant_id = tx.tenant_id();
    let target_created_at = sqlx::query_scalar::<_, DateTime<Utc>>(
        "SELECT created_at
           FROM messages
          WHERE tenant_id = $1 AND session_id = $2 AND id = $3",
    )
    .bind(tenant_id.into_inner())
    .bind(session_id.into_inner())
    .bind(message_id.into_inner())
    .fetch_optional(tx.conn())
    .await?
    .ok_or_else(|| StoreError::not_found("message", message_id))?;

    let is_participant = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (
             SELECT 1
               FROM session_participants
              WHERE tenant_id = $1 AND session_id = $2 AND user_id = $3
         )",
    )
    .bind(tenant_id.into_inner())
    .bind(session_id.into_inner())
    .bind(user_id.into_inner())
    .fetch_one(tx.conn())
    .await?;
    if !is_participant {
        return Err(StoreError::not_found("session participant", user_id));
    }

    let upserted = sqlx::query_as::<_, (Uuid, Uuid, DateTime<Utc>)>(
        "INSERT INTO session_read_cursors
             (id, tenant_id, space_id, session_id, user_id,
              last_read_message_id, read_at)
         SELECT $1, s.tenant_id, s.space_id, s.id, $4, $5, now()
           FROM sessions AS s
          WHERE s.tenant_id = $2 AND s.id = $3
         ON CONFLICT (tenant_id, session_id, user_id) DO UPDATE
            SET last_read_message_id = EXCLUDED.last_read_message_id,
                read_at = now()
          WHERE (
              SELECT (m.created_at, m.id)
                FROM messages AS m
               WHERE m.tenant_id = session_read_cursors.tenant_id
                 AND m.session_id = session_read_cursors.session_id
                 AND m.id = session_read_cursors.last_read_message_id
          ) < ($6::timestamptz, $5::uuid)
         RETURNING user_id, last_read_message_id, read_at",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id.into_inner())
    .bind(session_id.into_inner())
    .bind(user_id.into_inner())
    .bind(message_id.into_inner())
    .bind(target_created_at)
    .fetch_optional(tx.conn())
    .await?;

    let row = match upserted {
        Some(row) => row,
        None => sqlx::query_as::<_, (Uuid, Uuid, DateTime<Utc>)>(
            "SELECT user_id, last_read_message_id, read_at
               FROM session_read_cursors
              WHERE tenant_id = $1 AND session_id = $2 AND user_id = $3",
        )
        .bind(tenant_id.into_inner())
        .bind(session_id.into_inner())
        .bind(user_id.into_inner())
        .fetch_optional(tx.conn())
        .await?
        .ok_or_else(|| StoreError::not_found("session", session_id))?,
    };

    Ok(cursor_from_row(row))
}

/// Lists every recorded read cursor of a group conversation.
///
/// Results are ordered by `read_at` descending, then by `user_id` ascending.
pub async fn list_read_cursors(
    tx: &mut TenantTx<'_>,
    session_id: SessionId,
) -> Result<Vec<SessionReadCursor>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, (Uuid, Uuid, DateTime<Utc>)>(
        "SELECT user_id, last_read_message_id, read_at
           FROM session_read_cursors
          WHERE tenant_id = $1 AND session_id = $2
          ORDER BY read_at DESC, user_id",
    )
    .bind(tenant_id.into_inner())
    .bind(session_id.into_inner())
    .fetch_all(tx.conn())
    .await?;

    Ok(rows.into_iter().map(cursor_from_row).collect())
}

fn cursor_from_row(row: (Uuid, Uuid, DateTime<Utc>)) -> SessionReadCursor {
    let (user_id, last_read_message_id, read_at) = row;
    SessionReadCursor {
        user_id: UserId::new(user_id),
        last_read_message_id: MessageId::new(last_read_message_id),
        read_at,
    }
}
