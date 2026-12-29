//! Read-only public share links for chat sessions.
//!
//! The token itself is never stored. Callers hash it with SHA-256 and pass the
//! hex digest here; the global lookup only returns unrevoked, unexpired rows.

use chrono::{DateTime, Utc};
use lanting_types::{SessionId, SpaceId, UserId};
use uuid::Uuid;

use crate::Store;
use crate::error::{Result, StoreError};
use crate::models::SessionShareRow;
use crate::tx::TenantTx;

/// Fields required to create a share link.
#[derive(Clone, Debug)]
pub struct NewShare<'a> {
    /// Space containing the session.
    pub space_id: SpaceId,
    /// Session to share.
    pub session_id: SessionId,
    /// User creating the link.
    pub created_by_user_id: Option<UserId>,
    /// SHA-256 hex digest of the public token.
    pub token_hash: &'a str,
    /// Optional expiry.
    pub expires_at: Option<DateTime<Utc>>,
}

/// Creates a share row after checking the session belongs to the caller's
/// space and is not temporary.
pub async fn create(tx: &mut TenantTx<'_>, new: NewShare<'_>) -> Result<SessionShareRow> {
    let tenant_id = tx.tenant_id();
    let session = sqlx::query_as::<_, (bool,)>(
        "SELECT temporary FROM sessions
          WHERE tenant_id = $1
            AND space_id = $2
            AND id = $3
            AND app_session_write_access(id)",
    )
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.session_id.into_inner())
    .fetch_optional(tx.conn())
    .await?
    .ok_or_else(|| StoreError::not_found("session", new.session_id))?;
    if session.0 {
        return Err(StoreError::Conflict(
            "temporary chats cannot be shared".to_owned(),
        ));
    }

    let id = Uuid::new_v4();
    let row = sqlx::query_as::<_, SessionShareRow>(
        "INSERT INTO session_shares
             (id, tenant_id, space_id, session_id, created_by_user_id, token_hash, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         RETURNING *",
    )
    .bind(id)
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.session_id.into_inner())
    .bind(new.created_by_user_id.map(UserId::into_inner))
    .bind(new.token_hash)
    .bind(new.expires_at)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Lists the share metadata of one session in the caller's space.
pub async fn list_for_session(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    session_id: SessionId,
) -> Result<Vec<SessionShareRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, SessionShareRow>(
        "SELECT * FROM session_shares
          WHERE tenant_id = $1
            AND space_id = $2
            AND session_id = $3
            AND EXISTS (
                SELECT 1 FROM sessions AS s
                 WHERE s.tenant_id = session_shares.tenant_id
                   AND s.space_id = session_shares.space_id
                   AND s.id = session_shares.session_id
                   AND app_session_read_access(s.id)
            )
          ORDER BY created_at DESC, id",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(session_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Revokes one share link owned by the caller's space.
pub async fn revoke(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    share_id: Uuid,
) -> Result<SessionShareRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, SessionShareRow>(
        "UPDATE session_shares
            SET revoked_at = COALESCE(revoked_at, now())
          WHERE tenant_id = $1
            AND space_id = $2
            AND id = $3
            AND EXISTS (
                SELECT 1
                  FROM sessions AS s
                 WHERE s.tenant_id = session_shares.tenant_id
                   AND s.space_id = session_shares.space_id
                   AND s.id = session_shares.session_id
                   AND app_session_write_access(s.id)
            )
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(share_id)
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("session_share", share_id))
}

impl Store {
    /// Resolves an active public share by token hash.
    ///
    /// This is the one intentional lookup before a tenant is known. The token
    /// is a 256-bit random bearer secret, and only its SHA-256 digest is
    /// stored.
    pub async fn lookup_session_share(&self, token_hash: &str) -> Result<Option<SessionShareRow>> {
        let row = sqlx::query_as::<_, SessionShareRow>(
            "SELECT * FROM session_shares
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
