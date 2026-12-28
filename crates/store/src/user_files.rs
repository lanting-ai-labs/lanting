//! Personal file library metadata.

use lanting_types::{SpaceId, UserId};
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::{UserFileId, UserFileRow};
use crate::tx::TenantTx;

/// Maximum rows returned by one library query.
pub const MAX_LIST_LIMIT: i64 = 200;

/// Fields required to register one uploaded file.
#[derive(Clone, Debug)]
pub struct NewUserFile<'a> {
    /// Space containing the library item.
    pub space_id: SpaceId,
    /// User who owns the item.
    pub user_id: UserId,
    /// Original file name.
    pub name: &'a str,
    /// MIME type.
    pub mime: &'a str,
    /// `text`, `image`, `document`, `audio` or `video`.
    pub kind: &'a str,
    /// Object size in bytes.
    pub byte_size: i64,
    /// Object-storage key.
    pub object_key: &'a str,
}

/// Stores one file metadata row.
pub async fn create(tx: &mut TenantTx<'_>, new: NewUserFile<'_>) -> Result<UserFileRow> {
    let id = UserFileId::new(Uuid::new_v4());
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, UserFileRow>(
        "INSERT INTO user_files
             (id, tenant_id, space_id, user_id, name, mime, kind, byte_size, object_key)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
         RETURNING *",
    )
    .bind(id.into_inner())
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.user_id.into_inner())
    .bind(new.name)
    .bind(new.mime)
    .bind(new.kind)
    .bind(new.byte_size)
    .bind(new.object_key)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Lists one user's files in a space, newest first.
pub async fn list(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
    kind: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<UserFileRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, UserFileRow>(
        "SELECT *
           FROM user_files
          WHERE tenant_id = $1
            AND space_id = $2
            AND user_id = $3
            AND ($4::text IS NULL OR kind = $4)
          ORDER BY created_at DESC, id
          LIMIT $5 OFFSET $6",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .bind(kind)
    .bind(limit.clamp(1, MAX_LIST_LIMIT))
    .bind(offset.max(0))
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Loads one file owned by the caller.
pub async fn get(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
    id: UserFileId,
) -> Result<UserFileRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, UserFileRow>(
        "SELECT *
           FROM user_files
          WHERE tenant_id = $1 AND space_id = $2 AND user_id = $3 AND id = $4",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .bind(id.into_inner())
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("user_file", id))
}

/// Deletes one file owned by the caller and returns its metadata.
pub async fn delete(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
    id: UserFileId,
) -> Result<UserFileRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, UserFileRow>(
        "DELETE FROM user_files
          WHERE tenant_id = $1 AND space_id = $2 AND user_id = $3 AND id = $4
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .bind(id.into_inner())
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("user_file", id))
}
