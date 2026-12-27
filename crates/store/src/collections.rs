//! Repository for `collections`.
//!
//! A collection is a named grouping of documents inside one space; the name is
//! unique per space (enforced by `collections_tenant_space_name_key`), so a
//! duplicate create surfaces as [`StoreError::Conflict`]. Every statement
//! filters on `tenant_id` in addition to relying on row level security, like
//! the other repositories.

use lanting_types::SpaceId;
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::{CollectionId, CollectionRow};
use crate::tx::TenantTx;

/// The maximum number of collections a single [`list`] call returns.
pub const MAX_LIST_LIMIT: i64 = 200;

/// Fields required to create a collection.
#[derive(Clone, Debug)]
pub struct NewCollection<'a> {
    /// Space the collection lives in.
    pub space_id: SpaceId,
    /// Human readable name, unique inside the space.
    pub name: &'a str,
}

/// Creates a collection in the tenant of `tx` and returns the stored row.
pub async fn create(tx: &mut TenantTx<'_>, new: NewCollection<'_>) -> Result<CollectionRow> {
    let id = CollectionId::new(Uuid::new_v4());
    let tenant_id = tx.tenant_id();

    let row = sqlx::query_as::<_, CollectionRow>(
        "INSERT INTO collections (id, tenant_id, space_id, name)
         VALUES ($1, $2, $3, $4)
         RETURNING *",
    )
    .bind(id.into_inner())
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.name)
    .fetch_one(tx.conn())
    .await?;

    Ok(row)
}

/// Lists the collections of the tenant, newest first.
///
/// `space_id` narrows the list to one space; `limit` is clamped to
/// `1..=MAX_LIST_LIMIT`.
pub async fn list(
    tx: &mut TenantTx<'_>,
    space_id: Option<SpaceId>,
    limit: i64,
) -> Result<Vec<CollectionRow>> {
    let tenant_id = tx.tenant_id();
    let limit = limit.clamp(1, MAX_LIST_LIMIT);

    let rows = sqlx::query_as::<_, CollectionRow>(
        "SELECT *
           FROM collections
          WHERE tenant_id = $1
            AND ($2::uuid IS NULL OR space_id = $2)
          ORDER BY created_at DESC, id
          LIMIT $3",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.map(SpaceId::into_inner))
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;

    Ok(rows)
}

/// Renames a collection in one space.
pub async fn rename(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    id: CollectionId,
    name: &str,
) -> Result<CollectionRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, CollectionRow>(
        "UPDATE collections
            SET name = $4
          WHERE tenant_id = $1 AND space_id = $2 AND id = $3
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(id.into_inner())
    .bind(name)
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("collection", id))
}

/// Deletes a collection; the documents filed into it survive with
/// `collection_id = NULL` (`ON DELETE SET NULL`), their chunks stay searchable.
///
/// Returns [`StoreError::NotFound`] when the collection does not exist in this
/// tenant.
pub async fn delete(tx: &mut TenantTx<'_>, id: CollectionId) -> Result<()> {
    let tenant_id = tx.tenant_id();

    let deleted = sqlx::query("DELETE FROM collections WHERE tenant_id = $1 AND id = $2")
        .bind(tenant_id.into_inner())
        .bind(id.into_inner())
        .execute(tx.conn())
        .await?
        .rows_affected();

    if deleted == 0 {
        return Err(StoreError::not_found("collection", id));
    }

    Ok(())
}
