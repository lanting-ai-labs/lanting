//! Short-lived bearer tickets for Canvas artifact downloads.

use chrono::{DateTime, Utc};
use lanting_types::{SpaceId, UserId};
use uuid::Uuid;

use crate::Store;
use crate::error::{Result, StoreError};
use crate::models::ArtifactExportTokenRow;
use crate::tx::TenantTx;

/// Fields required to mint an artifact export ticket.
#[derive(Clone, Debug)]
pub struct NewArtifactExport<'a> {
    /// Space containing the artifact.
    pub space_id: SpaceId,
    /// Artifact being exported.
    pub artifact_id: Uuid,
    /// User who requested the download.
    pub created_by_user_id: Option<UserId>,
    /// SHA-256 hex digest of the bearer token.
    pub token_hash: &'a str,
    /// `original` or `json`.
    pub format: &'a str,
    /// Ticket expiration.
    pub expires_at: DateTime<Utc>,
}

/// Mints a ticket after confirming the caller can read the artifact.
pub async fn create(
    tx: &mut TenantTx<'_>,
    new: NewArtifactExport<'_>,
) -> Result<ArtifactExportTokenRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, ArtifactExportTokenRow>(
        "INSERT INTO artifact_export_tokens
             (id, tenant_id, space_id, artifact_id, created_by_user_id,
              token_hash, export_format, expires_at)
         SELECT $1, a.tenant_id, a.space_id, a.id, $5, $6, $7, $8
           FROM artifacts AS a
          WHERE a.tenant_id = $2
            AND a.space_id = $3
            AND a.id = $4
            AND app_session_read_access(a.session_id)
         RETURNING *",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.artifact_id)
    .bind(new.created_by_user_id.map(UserId::into_inner))
    .bind(new.token_hash)
    .bind(new.format)
    .bind(new.expires_at)
    .fetch_optional(tx.conn())
    .await?
    .ok_or_else(|| StoreError::not_found("artifact", new.artifact_id))?;
    Ok(row)
}

impl Store {
    /// Resolves an unexpired artifact export ticket by token hash.
    pub async fn lookup_artifact_export(
        &self,
        token_hash: &str,
    ) -> Result<Option<ArtifactExportTokenRow>> {
        let row = sqlx::query_as::<_, ArtifactExportTokenRow>(
            "SELECT *
               FROM artifact_export_tokens
              WHERE token_hash = $1
                AND expires_at > now()",
        )
        .bind(token_hash)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row)
    }

    /// Removes expired artifact export tickets.
    pub async fn purge_expired_artifact_exports(&self) -> Result<u64> {
        let deleted = sqlx::query("DELETE FROM artifact_export_tokens WHERE expires_at <= now()")
            .execute(&self.pool)
            .await?
            .rows_affected();
        Ok(deleted)
    }
}
