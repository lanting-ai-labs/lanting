//! Personalized Pulse digests.

use lanting_types::{SpaceId, UserId};
use serde_json::Value;
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::PulseDigestRow;
use crate::tx::TenantTx;

/// Fields required to store one Pulse digest.
#[derive(Clone, Debug)]
pub struct NewPulseDigest<'a> {
    /// Space the digest belongs to.
    pub space_id: SpaceId,
    /// User who owns the digest.
    pub user_id: UserId,
    /// Digest title.
    pub title: &'a str,
    /// Short summary.
    pub summary: &'a str,
    /// Structured digest items.
    pub items: Value,
}

/// Stores one Pulse digest.
pub async fn create(tx: &mut TenantTx<'_>, new: NewPulseDigest<'_>) -> Result<PulseDigestRow> {
    let id = Uuid::new_v4();
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, PulseDigestRow>(
        "INSERT INTO pulse_digests
             (id, tenant_id, space_id, user_id, title, summary, items)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         RETURNING *",
    )
    .bind(id)
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.user_id.into_inner())
    .bind(new.title)
    .bind(new.summary)
    .bind(new.items)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Lists digests for one user, newest first.
pub async fn list_for_user(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
    limit: i64,
) -> Result<Vec<PulseDigestRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, PulseDigestRow>(
        "SELECT * FROM pulse_digests
          WHERE tenant_id = $1 AND space_id = $2 AND user_id = $3
          ORDER BY created_at DESC, id DESC
          LIMIT $4",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .bind(limit.clamp(1, 100))
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Marks one digest read, keeping the first read timestamp.
pub async fn mark_read(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
    id: Uuid,
) -> Result<PulseDigestRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, PulseDigestRow>(
        "UPDATE pulse_digests
            SET read_at = COALESCE(read_at, now())
          WHERE tenant_id = $1 AND user_id = $2 AND id = $3 AND space_id = $4
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(user_id.into_inner())
    .bind(id)
    .bind(space_id.into_inner())
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("pulse_digest", id))
}
