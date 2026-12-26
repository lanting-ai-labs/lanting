//! Repository for `spaces`.

use lanting_types::SpaceId;
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::SpaceRow;
use crate::tx::TenantTx;

/// Creates a space in the tenant of `tx` and returns the stored row.
pub async fn create(tx: &mut TenantTx<'_>, name: &str) -> Result<SpaceRow> {
    let id = SpaceId::new(Uuid::new_v4());
    let tenant_id = tx.tenant_id();

    let row = sqlx::query_as::<_, SpaceRow>(
        "INSERT INTO spaces (id, tenant_id, name) VALUES ($1, $2, $3) RETURNING *",
    )
    .bind(id.into_inner())
    .bind(tenant_id.into_inner())
    .bind(name)
    .fetch_one(tx.conn())
    .await?;

    Ok(row)
}

/// Loads a space by id, or [`StoreError::NotFound`] when it does not exist in
/// this tenant.
pub async fn get(tx: &mut TenantTx<'_>, id: SpaceId) -> Result<SpaceRow> {
    let tenant_id = tx.tenant_id();

    let row =
        sqlx::query_as::<_, SpaceRow>("SELECT * FROM spaces WHERE tenant_id = $1 AND id = $2")
            .bind(tenant_id.into_inner())
            .bind(id.into_inner())
            .fetch_optional(tx.conn())
            .await?;

    row.ok_or_else(|| StoreError::not_found("space", id))
}

/// Lists all spaces of the current tenant.
pub async fn list(tx: &mut TenantTx<'_>) -> Result<Vec<SpaceRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, SpaceRow>(
        "SELECT *
           FROM spaces
          WHERE tenant_id = $1
          ORDER BY name, id",
    )
    .bind(tenant_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Renames a space.
pub async fn update(tx: &mut TenantTx<'_>, id: SpaceId, name: &str) -> Result<SpaceRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, SpaceRow>(
        "UPDATE spaces
            SET name = $3
          WHERE tenant_id = $1 AND id = $2
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(id.into_inner())
    .bind(name)
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("space", id))
}

/// Deletes a space and all tenant-scoped data that cascades from it.
pub async fn delete(tx: &mut TenantTx<'_>, id: SpaceId) -> Result<()> {
    let tenant_id = tx.tenant_id();
    let changed = sqlx::query("DELETE FROM spaces WHERE tenant_id = $1 AND id = $2")
        .bind(tenant_id.into_inner())
        .bind(id.into_inner())
        .execute(tx.conn())
        .await?
        .rows_affected();
    if changed == 0 {
        return Err(StoreError::not_found("space", id));
    }
    Ok(())
}
