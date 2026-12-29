//! Append-only audit trail repository.

use chrono::{DateTime, Utc};
use lanting_types::{SpaceId, UserId};
use serde_json::Value;

use crate::error::Result;
use crate::models::AuditEventRow;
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
    let event = sqlx::query_as::<_, AuditEventRow>(
        "INSERT INTO audit_events
             (tenant_id, space_id, user_id, action, resource, metadata)
         VALUES ($1, $2, $3, $4, $5, COALESCE($6, '{}'::jsonb))
         RETURNING id, tenant_id, space_id, user_id, action, resource, metadata, created_at",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .bind(action)
    .bind(resource)
    .bind(metadata)
    .fetch_one(tx.conn())
    .await?;
    crate::audit_webhooks::enqueue_event(tx, &event).await?;
    Ok(())
}

/// Lists the newest audit events of one space.
pub async fn list(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    limit: i64,
) -> Result<Vec<AuditEventRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, AuditEventRow>(
        "SELECT id, tenant_id, space_id, user_id, action, resource, metadata, created_at
           FROM audit_events
          WHERE tenant_id = $1 AND space_id = $2
          ORDER BY created_at DESC, id DESC
          LIMIT $3",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(limit.clamp(1, 500))
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Lists audit events with optional time and action filters.
pub async fn list_filtered(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    from: Option<DateTime<Utc>>,
    to: Option<DateTime<Utc>>,
    action: Option<&str>,
    limit: i64,
) -> Result<Vec<AuditEventRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, AuditEventRow>(
        "SELECT id, tenant_id, space_id, user_id, action, resource, metadata, created_at
           FROM audit_events
          WHERE tenant_id = $1
            AND space_id = $2
            AND ($3::timestamptz IS NULL OR created_at >= $3)
            AND ($4::timestamptz IS NULL OR created_at < $4)
            AND ($5::text IS NULL OR action = $5)
          ORDER BY created_at DESC, id DESC
          LIMIT $6",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(from)
    .bind(to)
    .bind(action)
    .bind(limit.clamp(1, 5000))
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}
