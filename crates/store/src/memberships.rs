//! Repository for tenant/space memberships.

use lanting_authz::Role;
use lanting_types::{SpaceId, UserId};

use crate::error::{Result, StoreError};
use crate::models::MembershipRow;
use crate::tx::TenantTx;

const MEMBERSHIP_COLUMNS: &str = "
    m.tenant_id,
    m.space_id,
    s.name AS space_name,
    s.description AS space_description,
    s.parent_space_id AS space_parent_space_id,
    s.inherit_from_parent AS space_inherit_from_parent,
    m.user_id,
    u.email,
    u.display_name,
    m.role,
    m.created_at
";

/// Lists the members of one space.
pub async fn list(tx: &mut TenantTx<'_>, space_id: SpaceId) -> Result<Vec<MembershipRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, MembershipRow>(&format!(
        "SELECT {MEMBERSHIP_COLUMNS}
           FROM memberships AS m
           JOIN spaces AS s ON s.tenant_id = m.tenant_id AND s.id = m.space_id
           JOIN users AS u ON u.id = m.user_id
          WHERE m.tenant_id = $1 AND m.space_id = $2 AND NOT u.is_service_account
          ORDER BY m.created_at, m.user_id"
    ))
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Lists every space membership of one user in the current tenant.
pub async fn list_for_user(tx: &mut TenantTx<'_>, user_id: UserId) -> Result<Vec<MembershipRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, MembershipRow>(&format!(
        "SELECT {MEMBERSHIP_COLUMNS}
           FROM memberships AS m
           JOIN spaces AS s ON s.tenant_id = m.tenant_id AND s.id = m.space_id
           JOIN users AS u ON u.id = m.user_id
          WHERE m.tenant_id = $1 AND m.user_id = $2
          ORDER BY s.name, m.space_id"
    ))
    .bind(tenant_id.into_inner())
    .bind(user_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Loads one membership.
pub async fn get(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
) -> Result<Option<MembershipRow>> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, MembershipRow>(&format!(
        "SELECT {MEMBERSHIP_COLUMNS}
           FROM memberships AS m
           JOIN spaces AS s ON s.tenant_id = m.tenant_id AND s.id = m.space_id
           JOIN users AS u ON u.id = m.user_id
          WHERE m.tenant_id = $1 AND m.space_id = $2 AND m.user_id = $3"
    ))
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .fetch_optional(tx.conn())
    .await?;
    Ok(row)
}

/// Creates or replaces a user's role in one space.
pub async fn upsert(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
    role: Role,
) -> Result<MembershipRow> {
    let tenant_id = tx.tenant_id();
    sqlx::query(
        "INSERT INTO memberships (tenant_id, space_id, user_id, role)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (tenant_id, space_id, user_id) DO UPDATE
            SET role = EXCLUDED.role",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .bind(role.as_db())
    .execute(tx.conn())
    .await?;
    get(tx, space_id, user_id)
        .await?
        .ok_or_else(|| StoreError::not_found("membership", user_id))
}

/// Inserts a membership only when none exists, preserving any current role.
pub async fn insert_if_absent(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
    role: Role,
) -> Result<bool> {
    let tenant_id = tx.tenant_id();
    let inserted = sqlx::query(
        "INSERT INTO memberships (tenant_id, space_id, user_id, role)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (tenant_id, space_id, user_id) DO NOTHING",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .bind(role.as_db())
    .execute(tx.conn())
    .await?
    .rows_affected()
        == 1;
    Ok(inserted)
}

/// Updates a member's role and returns the updated row.
pub async fn update_role(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
    role: Role,
) -> Result<MembershipRow> {
    let tenant_id = tx.tenant_id();
    let changed = sqlx::query(
        "UPDATE memberships
            SET role = $4
          WHERE tenant_id = $1 AND space_id = $2 AND user_id = $3",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .bind(role.as_db())
    .execute(tx.conn())
    .await?
    .rows_affected();
    if changed == 0 {
        return Err(StoreError::not_found("membership", user_id));
    }
    get(tx, space_id, user_id)
        .await?
        .ok_or_else(|| StoreError::not_found("membership", user_id))
}

/// Deletes one membership.
pub async fn delete(tx: &mut TenantTx<'_>, space_id: SpaceId, user_id: UserId) -> Result<()> {
    let tenant_id = tx.tenant_id();
    let changed = sqlx::query(
        "DELETE FROM memberships
          WHERE tenant_id = $1 AND space_id = $2 AND user_id = $3",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .execute(tx.conn())
    .await?
    .rows_affected();
    if changed == 0 {
        return Err(StoreError::not_found("membership", user_id));
    }
    Ok(())
}

/// Counts owners of one space.
pub async fn owner_count(tx: &mut TenantTx<'_>, space_id: SpaceId) -> Result<i64> {
    let tenant_id = tx.tenant_id();
    let count = sqlx::query_scalar(
        "SELECT count(*)
           FROM memberships AS m
           JOIN users AS u ON u.id = m.user_id
          WHERE m.tenant_id = $1
            AND m.space_id = $2
            AND m.role = 'owner'
            AND NOT u.is_service_account",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .fetch_one(tx.conn())
    .await?;
    Ok(count)
}
