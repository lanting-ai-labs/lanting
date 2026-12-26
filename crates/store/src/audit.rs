//! Append-only audit trail repository.

use lanting_types::{SpaceId, UserId};
use serde_json::Value;

use crate::error::Result;
use crate::tx::TenantTx;

/// Records one authorized action.
pub async fn record(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
    action: &str,
    resource: &str,
    metadata: Option<Value>,
) -> Result<()> {
    let tenant_id = tx.tenant_id();
    sqlx::query(
        "INSERT INTO audit_events
             (tenant_id, space_id, user_id, action, resource, metadata)
         VALUES ($1, $2, $3, $4, $5, COALESCE($6, '{}'::jsonb))",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .bind(action)
    .bind(resource)
    .bind(metadata)
    .execute(tx.conn())
    .await?;
    Ok(())
}
