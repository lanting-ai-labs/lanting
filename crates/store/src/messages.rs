//! Repository for `messages`.

use lanting_types::{MessageId, Part, Role, RunId, SessionId};
use sqlx::types::Json;
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::{MessageRow, role_to_db};
use crate::tx::TenantTx;

/// The maximum number of messages a single [`list_by_session`] call returns.
pub const MAX_LIST_LIMIT: i64 = 500;

/// Fields required to append a message to a session.
#[derive(Clone, Debug)]
pub struct NewMessage<'a> {
    /// Session the message belongs to.
    pub session_id: SessionId,
    /// Author role.
    pub role: Role,
    /// Ordered content parts.
    pub parts: &'a [Part],
    /// Run that produced the message, when applicable.
    pub run_id: Option<RunId>,
}

/// Appends a message to a session and returns the stored row.
///
/// `space_id` is copied from the session inside the statement, so the caller
/// cannot attach a message to a space it does not belong to. A session that
/// does not exist in this tenant yields [`StoreError::NotFound`].
pub async fn insert(tx: &mut TenantTx<'_>, new: NewMessage<'_>) -> Result<MessageRow> {
    let id = MessageId::new(Uuid::new_v4());
    let tenant_id = tx.tenant_id();

    let row = sqlx::query_as::<_, MessageRow>(
        "INSERT INTO messages (id, tenant_id, space_id, session_id, role, parts, run_id)
         SELECT $1, $2, s.space_id, s.id, $3, $4, $5
           FROM sessions AS s
          WHERE s.tenant_id = $2 AND s.id = $6
         RETURNING *",
    )
    .bind(id.into_inner())
    .bind(tenant_id.into_inner())
    .bind(role_to_db(new.role))
    .bind(Json(new.parts))
    .bind(new.run_id.map(RunId::into_inner))
    .bind(new.session_id.into_inner())
    .fetch_optional(tx.conn())
    .await?;

    row.ok_or_else(|| StoreError::not_found("session", new.session_id))
}

/// Lists the messages of a session in chronological order.
pub async fn list_by_session(
    tx: &mut TenantTx<'_>,
    session_id: SessionId,
    limit: i64,
) -> Result<Vec<MessageRow>> {
    let tenant_id = tx.tenant_id();
    let limit = limit.clamp(1, MAX_LIST_LIMIT);

    let rows = sqlx::query_as::<_, MessageRow>(
        "SELECT * FROM messages
          WHERE tenant_id = $1 AND session_id = $2
          ORDER BY created_at, id
          LIMIT $3",
    )
    .bind(tenant_id.into_inner())
    .bind(session_id.into_inner())
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;

    Ok(rows)
}

/// Lists the most recent messages of a session in chronological order.
///
/// The newest `limit` rows are selected, then sorted oldest-first so callers
/// can render or replay them directly while long sessions stay bounded.
pub async fn list_recent_by_session(
    tx: &mut TenantTx<'_>,
    session_id: SessionId,
    limit: i64,
) -> Result<Vec<MessageRow>> {
    let tenant_id = tx.tenant_id();
    let limit = limit.clamp(1, MAX_LIST_LIMIT);

    let rows = sqlx::query_as::<_, MessageRow>(
        "SELECT * FROM (
             SELECT * FROM messages
              WHERE tenant_id = $1 AND session_id = $2
              ORDER BY created_at DESC, id DESC
              LIMIT $3
         ) recent
         ORDER BY created_at, id",
    )
    .bind(tenant_id.into_inner())
    .bind(session_id.into_inner())
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;

    Ok(rows)
}

/// Lists every message of a session in chronological order, for exports.
pub async fn list_all_by_session(
    tx: &mut TenantTx<'_>,
    session_id: SessionId,
) -> Result<Vec<MessageRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, MessageRow>(
        "SELECT * FROM messages
          WHERE tenant_id = $1 AND session_id = $2
          ORDER BY created_at, id",
    )
    .bind(tenant_id.into_inner())
    .bind(session_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Lists messages strictly before `before_message_id`, or the whole transcript
/// when no anchor is given. The anchor must belong to `session_id`.
pub async fn list_before_message(
    tx: &mut TenantTx<'_>,
    session_id: SessionId,
    before_message_id: Option<MessageId>,
) -> Result<Vec<MessageRow>> {
    let Some(before_message_id) = before_message_id else {
        return list_all_by_session(tx, session_id).await;
    };
    let tenant_id = tx.tenant_id();
    let anchor = sqlx::query_as::<_, MessageRow>(
        "SELECT * FROM messages
          WHERE tenant_id = $1 AND session_id = $2 AND id = $3",
    )
    .bind(tenant_id.into_inner())
    .bind(session_id.into_inner())
    .bind(before_message_id.into_inner())
    .fetch_optional(tx.conn())
    .await?
    .ok_or_else(|| StoreError::not_found("message", before_message_id))?;

    let rows = sqlx::query_as::<_, MessageRow>(
        "SELECT * FROM messages
          WHERE tenant_id = $1
            AND session_id = $2
            AND (created_at, id) < ($3, $4)
          ORDER BY created_at, id",
    )
    .bind(tenant_id.into_inner())
    .bind(session_id.into_inner())
    .bind(anchor.created_at)
    .bind(anchor.id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}
