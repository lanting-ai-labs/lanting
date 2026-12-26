//! Repository for one-time workspace invitations.

use chrono::{DateTime, Utc};
use lanting_authz::Role;
use lanting_types::{SpaceId, UserId};
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::InvitationRow;
use crate::tx::TenantTx;

/// Fields required to create an invitation.
#[derive(Clone, Debug)]
pub struct NewInvitation<'a> {
    /// Target space.
    pub space_id: SpaceId,
    /// Normalized invitee email.
    pub email: &'a str,
    /// Role granted on acceptance.
    pub role: Role,
    /// SHA-256 hash of the one-time token.
    pub token_hash: &'a str,
    /// Creator, when known.
    pub created_by: Option<UserId>,
    /// Expiry timestamp.
    pub expires_at: DateTime<Utc>,
}

/// Creates an invitation and returns its stored row.
pub async fn create(tx: &mut TenantTx<'_>, new: NewInvitation<'_>) -> Result<InvitationRow> {
    let id = Uuid::new_v4();
    let tenant_id = tx.tenant_id();
    let email = new.email.trim().to_ascii_lowercase();
    let row = sqlx::query_as::<_, InvitationRow>(
        "INSERT INTO invitations
             (id, tenant_id, space_id, email, role, token_hash, created_by, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         RETURNING *",
    )
    .bind(id)
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(email)
    .bind(new.role.as_db())
    .bind(new.token_hash)
    .bind(new.created_by.map(UserId::into_inner))
    .bind(new.expires_at)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Lists invitations of one space, newest first.
pub async fn list(tx: &mut TenantTx<'_>, space_id: SpaceId) -> Result<Vec<InvitationRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, InvitationRow>(
        "SELECT *
           FROM invitations
          WHERE tenant_id = $1 AND space_id = $2
          ORDER BY created_at DESC, id",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Revokes a live invitation.
pub async fn revoke(tx: &mut TenantTx<'_>, id: Uuid) -> Result<InvitationRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, InvitationRow>(
        "UPDATE invitations
            SET revoked_at = COALESCE(revoked_at, now())
          WHERE tenant_id = $1 AND id = $2
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("invitation", id))
}

/// Finds a live invitation by token hash and locks it for acceptance.
pub async fn find_live_for_update(
    tx: &mut TenantTx<'_>,
    token_hash: &str,
    now: DateTime<Utc>,
) -> Result<Option<InvitationRow>> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, InvitationRow>(
        "SELECT *
           FROM invitations
          WHERE tenant_id = $1
            AND token_hash = $2
            AND accepted_at IS NULL
            AND revoked_at IS NULL
            AND expires_at > $3
          FOR UPDATE",
    )
    .bind(tenant_id.into_inner())
    .bind(token_hash)
    .bind(now)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row)
}

/// Marks an invitation accepted.
pub async fn accept(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    user_id: UserId,
    now: DateTime<Utc>,
) -> Result<InvitationRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, InvitationRow>(
        "UPDATE invitations
            SET accepted_at = $3,
                accepted_by = $4
          WHERE tenant_id = $1 AND id = $2
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(id)
    .bind(now)
    .bind(user_id.into_inner())
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("invitation", id))
}
