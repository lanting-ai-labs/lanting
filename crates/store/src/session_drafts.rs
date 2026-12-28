//! Private composer drafts attached to one user and one session.

use lanting_types::{SessionId, SpaceId, UserId};

use crate::error::{Result, StoreError};
use crate::models::SessionDraftRow;
use crate::tx::TenantTx;

/// Ensures the session exists in the caller's space before a draft operation.
async fn ensure_session(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    session_id: SessionId,
) -> Result<()> {
    let tenant_id = tx.tenant_id();
    let found = sqlx::query_scalar::<_, uuid::Uuid>(
        "SELECT id FROM sessions
          WHERE tenant_id = $1 AND space_id = $2 AND id = $3",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(session_id.into_inner())
    .fetch_optional(tx.conn())
    .await?;
    found
        .map(|_| ())
        .ok_or_else(|| StoreError::not_found("session", session_id))
}

/// Loads one user's draft for a session, if any.
pub async fn get(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    session_id: SessionId,
    user_id: UserId,
) -> Result<Option<SessionDraftRow>> {
    ensure_session(tx, space_id, session_id).await?;
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, SessionDraftRow>(
        "SELECT * FROM session_drafts
          WHERE tenant_id = $1
            AND space_id = $2
            AND session_id = $3
            AND user_id = $4",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(session_id.into_inner())
    .bind(user_id.into_inner())
    .fetch_optional(tx.conn())
    .await?;
    Ok(row)
}

/// Saves a non-empty draft or deletes the row when the composer is cleared.
pub async fn save(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    session_id: SessionId,
    user_id: UserId,
    text: &str,
) -> Result<Option<SessionDraftRow>> {
    ensure_session(tx, space_id, session_id).await?;
    let tenant_id = tx.tenant_id();
    if text.is_empty() {
        sqlx::query(
            "DELETE FROM session_drafts
              WHERE tenant_id = $1
                AND space_id = $2
                AND session_id = $3
                AND user_id = $4",
        )
        .bind(tenant_id.into_inner())
        .bind(space_id.into_inner())
        .bind(session_id.into_inner())
        .bind(user_id.into_inner())
        .execute(tx.conn())
        .await?;
        return Ok(None);
    }

    let row = sqlx::query_as::<_, SessionDraftRow>(
        "INSERT INTO session_drafts
             (tenant_id, space_id, session_id, user_id, text)
         SELECT s.tenant_id, s.space_id, s.id, $4, $5
           FROM sessions AS s
          WHERE s.tenant_id = $1
            AND s.space_id = $2
            AND s.id = $3
         ON CONFLICT (session_id, user_id) DO UPDATE
            SET text = EXCLUDED.text,
                updated_at = now()
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(session_id.into_inner())
    .bind(user_id.into_inner())
    .bind(text)
    .fetch_optional(tx.conn())
    .await?
    .ok_or_else(|| StoreError::not_found("session", session_id))?;
    Ok(Some(row))
}

/// Lists one user's drafts in a space for personal-data export.
pub async fn list_for_space_user(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
) -> Result<Vec<SessionDraftRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, SessionDraftRow>(
        "SELECT * FROM session_drafts
          WHERE tenant_id = $1 AND space_id = $2 AND user_id = $3
          ORDER BY updated_at DESC, session_id",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}
