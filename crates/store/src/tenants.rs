//! Repository for `tenants`.
//!
//! `tenants` is a global table, but its policy only exposes the row whose `id`
//! equals `current_setting('app.tenant_id')`. Provisioning therefore opens a
//! tenant transaction for the *new* tenant id and inserts the row inside it.

use crate::error::{Result, StoreError};
use crate::models::TenantRow;
use crate::tx::TenantTx;

/// Creates the tenant row for the tenant of `tx`.
///
/// The tenant id is taken from the transaction, which is the only id the
/// policy on `tenants` allows to be inserted. A slug that is already taken
/// surfaces as [`StoreError::Conflict`].
pub async fn create(tx: &mut TenantTx<'_>, slug: &str, name: &str) -> Result<TenantRow> {
    let tenant_id = tx.tenant_id();

    let row = sqlx::query_as::<_, TenantRow>(
        "INSERT INTO tenants (id, slug, name) VALUES ($1, $2, $3) RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(slug)
    .bind(name)
    .fetch_one(tx.conn())
    .await?;

    Ok(row)
}

/// Loads the tenant of `tx`.
pub async fn get(tx: &mut TenantTx<'_>) -> Result<TenantRow> {
    let tenant_id = tx.tenant_id();

    let row = sqlx::query_as::<_, TenantRow>("SELECT * FROM tenants WHERE id = $1")
        .bind(tenant_id.into_inner())
        .fetch_optional(tx.conn())
        .await?;

    row.ok_or_else(|| StoreError::not_found("tenant", tenant_id))
}
