//! Revocable public links for Canvas artifacts.

use chrono::{DateTime, Utc};
use lanting_types::{SpaceId, UserId};
use uuid::Uuid;

use crate::Store;
use crate::error::{Result, StoreError};
use crate::models::ArtifactShareRow;
use crate::tx::TenantTx;

/// Fields required to create an artifact share link.
#[derive(Clone, Debug)]
pub struct NewArtifactShare<'a> {
    /// Space containing the artifact.
    pub space_id: SpaceId,
    /// Artifact to share.
    pub artifact_id: Uuid,
    /// User creating the link.
    pub created_by_user_id: Option<UserId>,
    /// SHA-256 hex digest of the public token.
    pub token_hash: &'a str,
    /// Optional expiry.
    pub expires_at: Option<DateTime<Utc>>,
}

/// Creates a share link after confirming the artifact belongs to the space.
pub async fn create(tx: &mut TenantTx<'_>, new: NewArtifactShare<'_>) -> Result<ArtifactShareRow> {
    let tenant_id = tx.tenant_id();
    let exists = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (
             SELECT 1
               FROM artifacts
              WHERE tenant_id = $1
                AND space_id = $2
                AND id = $3
                AND app_session_write_access(session_id)
         )",
    )
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.artifact_id)
    .fetch_one(tx.conn())
    .await?;
    if !exists {
        return Err(StoreError::not_found("artifact", new.artifact_id));
    }

    let row = sqlx::query_as::<_, ArtifactShareRow>(
        "INSERT INTO artifact_shares
             (id, tenant_id, space_id, artifact_id, created_by_user_id, token_hash, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         RETURNING *",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.artifact_id)
    .bind(new.created_by_user_id.map(UserId::into_inner))
    .bind(new.token_hash)
    .bind(new.expires_at)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Lists share metadata for one artifact, newest first.
pub async fn list_for_artifact(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    artifact_id: Uuid,
) -> Result<Vec<ArtifactShareRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, ArtifactShareRow>(
        "SELECT *
           FROM artifact_shares
          WHERE tenant_id = $1 AND space_id = $2 AND artifact_id = $3
          ORDER BY created_at DESC, id",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(artifact_id)
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Revokes one share link; repeated revocation is idempotent.
pub async fn revoke(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    share_id: Uuid,
) -> Result<ArtifactShareRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, ArtifactShareRow>(
        "UPDATE artifact_shares
            SET revoked_at = COALESCE(revoked_at, now())
          WHERE tenant_id = $1
            AND space_id = $2
            AND id = $3
            AND EXISTS (
                SELECT 1
                  FROM artifacts AS a
                 WHERE a.tenant_id = artifact_shares.tenant_id
                   AND a.space_id = artifact_shares.space_id
                   AND a.id = artifact_shares.artifact_id
                   AND app_session_write_access(a.session_id)
            )
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(share_id)
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("artifact_share", share_id))
}

impl Store {
    /// Resolves an active public artifact share by token hash.
    pub async fn lookup_artifact_share(
        &self,
        token_hash: &str,
    ) -> Result<Option<ArtifactShareRow>> {
        let row = sqlx::query_as::<_, ArtifactShareRow>(
            "SELECT *
               FROM artifact_shares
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
