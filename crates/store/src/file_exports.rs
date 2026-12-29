//! Short-lived bearer tickets for downloading personal files.

use chrono::{DateTime, Utc};
use lanting_types::{SpaceId, TenantId, UserId};
use uuid::Uuid;

use crate::Store;
use crate::error::{Result, StoreError};
use crate::models::UserFileId;
use crate::tx::TenantTx;

/// Fields required to mint a personal file export ticket.
#[derive(Clone, Debug)]
pub struct NewFileExport<'a> {
    /// Space containing the file.
    pub space_id: SpaceId,
    /// File being exported.
    pub file_id: UserFileId,
    /// User who requested the download.
    pub created_by_user_id: UserId,
    /// SHA-256 hex digest of the bearer token.
    pub token_hash: &'a str,
    /// Ticket expiration.
    pub expires_at: DateTime<Utc>,
}

/// A row of `file_export_tokens`.
#[derive(Clone, Debug, PartialEq)]
pub struct FileExportTokenRow {
    /// Ticket identifier.
    pub id: Uuid,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space containing the file.
    pub space_id: SpaceId,
    /// File being exported.
    pub file_id: UserFileId,
    /// User who requested the download, when still known.
    pub created_by_user_id: Option<UserId>,
    /// SHA-256 hex digest of the bearer token.
    pub token_hash: String,
    /// Ticket expiration.
    pub expires_at: DateTime<Utc>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

impl<'r> sqlx::FromRow<'r, sqlx::postgres::PgRow> for FileExportTokenRow {
    fn from_row(row: &'r sqlx::postgres::PgRow) -> std::result::Result<Self, sqlx::Error> {
        use sqlx::Row as _;

        Ok(Self {
            id: row.try_get("id")?,
            tenant_id: TenantId::new(row.try_get("tenant_id")?),
            space_id: SpaceId::new(row.try_get("space_id")?),
            file_id: UserFileId::new(row.try_get("file_id")?),
            created_by_user_id: row
                .try_get::<Option<Uuid>, _>("created_by_user_id")?
                .map(UserId::new),
            token_hash: row.try_get("token_hash")?,
            expires_at: row.try_get("expires_at")?,
            created_at: row.try_get("created_at")?,
        })
    }
}

/// Mints a ticket only when the personal file belongs to the tenant, space,
/// and requesting user.
pub async fn create(tx: &mut TenantTx<'_>, new: NewFileExport<'_>) -> Result<FileExportTokenRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, FileExportTokenRow>(
        "INSERT INTO file_export_tokens
             (id, tenant_id, space_id, file_id, created_by_user_id, token_hash, expires_at)
         SELECT $1, tenant_id, space_id, id, $5, $6, $7
           FROM user_files
          WHERE tenant_id = $2
            AND space_id = $3
            AND id = $4
            AND user_id = $5
         RETURNING *",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.file_id.into_inner())
    .bind(new.created_by_user_id.into_inner())
    .bind(new.token_hash)
    .bind(new.expires_at)
    .fetch_optional(tx.conn())
    .await?
    .ok_or_else(|| StoreError::not_found("user_file", new.file_id))?;
    Ok(row)
}

impl Store {
    /// Resolves an unexpired personal file export ticket by token hash.
    pub async fn lookup_file_export(&self, token_hash: &str) -> Result<Option<FileExportTokenRow>> {
        let row = sqlx::query_as::<_, FileExportTokenRow>(
            "SELECT *
               FROM file_export_tokens
              WHERE token_hash = $1
                AND expires_at > now()",
        )
        .bind(token_hash)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row)
    }

    /// Removes expired personal file export tickets.
    pub async fn purge_expired_file_exports(&self) -> Result<u64> {
        let deleted = sqlx::query("DELETE FROM file_export_tokens WHERE expires_at <= now()")
            .execute(&self.pool)
            .await?
            .rows_affected();
        Ok(deleted)
    }
}
