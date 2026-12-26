//! Repository for `sessions`.
//!
//! Every statement filters on `tenant_id` as well as relying on row level
//! security, so a missing tenant context can never widen the result set.

use types::{ProjectId, SessionId, SpaceId};
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::SessionRow;
use crate::tx::TenantTx;

/// The maximum number of sessions a single [`list`] call returns.
pub const MAX_LIST_LIMIT: i64 = 200;

/// Fields required to create a session.
#[derive(Clone, Debug)]
pub struct NewSession<'a> {
    /// Space the session lives in.
    pub space_id: SpaceId,
    /// Optional project the session belongs to.
    pub project_id: Option<ProjectId>,
    /// Title shown in the sidebar.
    pub title: &'a str,
}

/// Creates a session in the tenant of `tx` and returns the stored row.
pub async fn create(tx: &mut TenantTx<'_>, new: NewSession<'_>) -> Result<SessionRow> {
    let id = SessionId::new(Uuid::new_v4());
    let tenant_id = tx.tenant_id();

    let row = sqlx::query_as::<_, SessionRow>(
        "INSERT INTO sessions (id, tenant_id, space_id, project_id, title)
         VALUES ($1, $2, $3, $4, $5)
         RETURNING *",
    )
    .bind(id.into_inner())
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.project_id.map(ProjectId::into_inner))
    .bind(new.title)
    .fetch_one(tx.conn())
    .await?;

    Ok(row)
}

/// Loads a session by id, or [`StoreError::NotFound`] when it does not exist
/// in this tenant.
pub async fn get(tx: &mut TenantTx<'_>, id: SessionId) -> Result<SessionRow> {
    let tenant_id = tx.tenant_id();

    let row =
        sqlx::query_as::<_, SessionRow>("SELECT * FROM sessions WHERE tenant_id = $1 AND id = $2")
            .bind(tenant_id.into_inner())
            .bind(id.into_inner())
            .fetch_optional(tx.conn())
            .await?;

    row.ok_or_else(|| StoreError::not_found("session", id))
}

/// Lists sessions of the tenant, newest first.
///
/// `space_id` narrows the list to one space; `include_archived` decides
/// whether archived sessions are returned.
pub async fn list(
    tx: &mut TenantTx<'_>,
    space_id: Option<SpaceId>,
    include_archived: bool,
    limit: i64,
) -> Result<Vec<SessionRow>> {
    let tenant_id = tx.tenant_id();
    let limit = limit.clamp(1, MAX_LIST_LIMIT);

    let rows = sqlx::query_as::<_, SessionRow>(
        "SELECT * FROM sessions
          WHERE tenant_id = $1
            AND ($2::uuid IS NULL OR space_id = $2)
            AND ($3::boolean OR NOT archived)
          ORDER BY updated_at DESC, id
          LIMIT $4",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.map(SpaceId::into_inner))
    .bind(include_archived)
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;

    Ok(rows)
}

/// Sets the title of a session and bumps `updated_at`.
pub async fn rename(tx: &mut TenantTx<'_>, id: SessionId, title: &str) -> Result<SessionRow> {
    let tenant_id = tx.tenant_id();

    let row = sqlx::query_as::<_, SessionRow>(
        "UPDATE sessions
            SET title = $3, updated_at = now()
          WHERE tenant_id = $1 AND id = $2
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(id.into_inner())
    .bind(title)
    .fetch_optional(tx.conn())
    .await?;

    row.ok_or_else(|| StoreError::not_found("session", id))
}

/// Archives or restores a session and bumps `updated_at`.
pub async fn set_archived(
    tx: &mut TenantTx<'_>,
    id: SessionId,
    archived: bool,
) -> Result<SessionRow> {
    let tenant_id = tx.tenant_id();

    let row = sqlx::query_as::<_, SessionRow>(
        "UPDATE sessions
            SET archived = $3, updated_at = now()
          WHERE tenant_id = $1 AND id = $2
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(id.into_inner())
    .bind(archived)
    .fetch_optional(tx.conn())
    .await?;

    row.ok_or_else(|| StoreError::not_found("session", id))
}
