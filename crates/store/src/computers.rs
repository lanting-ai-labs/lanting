//! Repository for `computers`.
//!
//! A computer is a remote desktop container owned by one user inside one
//! space (migration `0004_computers.sql`). The row is the durable state; the
//! container itself is driven by `lanting-computer::ComputerRuntime`.
//!
//! Every statement filters on `tenant_id` in addition to relying on row level
//! security, like the other repositories.

use chrono::{DateTime, Utc};
use lanting_types::{SpaceId, UserId};
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::{ComputerId, ComputerRow, ComputerState};
use crate::tx::TenantTx;

/// The maximum number of computers a single [`list`] call returns.
pub const MAX_LIST_LIMIT: i64 = 200;

/// Fields required to create a computer row.
///
/// The row is always created in `provisioning`: the container has not been
/// started yet, and the manager flips it to `ready` once the runtime answered.
#[derive(Clone, Debug)]
pub struct NewComputer<'a> {
    /// Space the computer lives in.
    pub space_id: SpaceId,
    /// User that owns the computer.
    pub owner_user_id: UserId,
    /// Human readable name.
    pub name: &'a str,
    /// Container image to run.
    pub image: &'a str,
    /// CPU limit in whole cores.
    pub cpu_limit: i32,
    /// Memory limit in MiB.
    pub memory_mb: i32,
    /// Key of the persistent workspace volume.
    pub volume_key: &'a str,
    /// Lease deadline, when the computer expires on its own.
    pub expires_at: Option<DateTime<Utc>>,
}

/// Creates a computer in the tenant of `tx` and returns the stored row.
pub async fn create(tx: &mut TenantTx<'_>, new: NewComputer<'_>) -> Result<ComputerRow> {
    let id = ComputerId::new(Uuid::new_v4());
    let tenant_id = tx.tenant_id();

    let row = sqlx::query_as::<_, ComputerRow>(
        "INSERT INTO computers
             (id, tenant_id, space_id, owner_user_id, name, image, state,
              cpu_limit, memory_mb, volume_key, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
         RETURNING *",
    )
    .bind(id.into_inner())
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.owner_user_id.into_inner())
    .bind(new.name)
    .bind(new.image)
    .bind(ComputerState::Provisioning.as_db())
    .bind(new.cpu_limit)
    .bind(new.memory_mb)
    .bind(new.volume_key)
    .bind(new.expires_at)
    .fetch_one(tx.conn())
    .await?;

    Ok(row)
}

/// Loads a computer by id, or [`StoreError::NotFound`] when it does not exist
/// in this tenant.
pub async fn get(tx: &mut TenantTx<'_>, id: ComputerId) -> Result<ComputerRow> {
    let tenant_id = tx.tenant_id();

    let row = sqlx::query_as::<_, ComputerRow>(
        "SELECT * FROM computers WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id.into_inner())
    .bind(id.into_inner())
    .fetch_optional(tx.conn())
    .await?;

    row.ok_or_else(|| StoreError::not_found("computer", id))
}

/// Lists the live (not `destroyed`) computers of the tenant, newest first.
///
/// `space_id` narrows the list to one space; `limit` is clamped to
/// `1..=MAX_LIST_LIMIT`.
pub async fn list(
    tx: &mut TenantTx<'_>,
    space_id: Option<SpaceId>,
    limit: i64,
) -> Result<Vec<ComputerRow>> {
    let tenant_id = tx.tenant_id();
    let limit = limit.clamp(1, MAX_LIST_LIMIT);

    let rows = sqlx::query_as::<_, ComputerRow>(
        "SELECT *
           FROM computers
          WHERE tenant_id = $1
            AND ($2::uuid IS NULL OR space_id = $2)
            AND state <> 'destroyed'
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

/// Counts the live (not `destroyed`) computers of one space.
///
/// This is the query behind the per-space quota of `ComputerManager`.
pub async fn count_active(tx: &mut TenantTx<'_>, space_id: SpaceId) -> Result<i64> {
    let tenant_id = tx.tenant_id();

    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)
           FROM computers
          WHERE tenant_id = $1
            AND space_id = $2
            AND state <> 'destroyed'",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .fetch_one(tx.conn())
    .await?;

    Ok(count)
}

/// Moves a computer to `state` and stamps `updated_at`.
///
/// The transition rules are enforced by `lanting-computer`, not here; the
/// repository only writes the new value. Returns [`StoreError::NotFound`] when
/// the computer does not exist in this tenant.
pub async fn update_state(
    tx: &mut TenantTx<'_>,
    id: ComputerId,
    state: ComputerState,
) -> Result<ComputerRow> {
    let tenant_id = tx.tenant_id();

    let row = sqlx::query_as::<_, ComputerRow>(
        "UPDATE computers
            SET state = $3, updated_at = now()
          WHERE tenant_id = $1 AND id = $2
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(id.into_inner())
    .bind(state.as_db())
    .fetch_optional(tx.conn())
    .await?;

    row.ok_or_else(|| StoreError::not_found("computer", id))
}
