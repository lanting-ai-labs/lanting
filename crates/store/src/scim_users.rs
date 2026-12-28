//! Persistence for SCIM-provisioned workspace identities.

use lanting_authz::Role;
use lanting_types::{SpaceId, UserId};

use crate::error::Result;
use crate::models::ScimUserRow;
use crate::tx::TenantTx;

const SCIM_USER_SELECT: &str = "
    SELECT COALESCE(m.tenant_id, s.tenant_id) AS tenant_id,
           COALESCE(m.space_id, s.space_id) AS space_id,
           u.id AS user_id,
           s.external_id,
           COALESCE(s.user_name, u.email) AS user_name,
           COALESCE(s.display_name, u.display_name) AS display_name,
           COALESCE(m.role, s.role) AS role,
           CASE
               WHEN s.user_id IS NULL THEN m.user_id IS NOT NULL
               ELSE s.active AND m.user_id IS NOT NULL
           END AS active,
           COALESCE(s.created_at, m.created_at) AS created_at,
           GREATEST(
               COALESCE(s.updated_at, s.created_at),
               COALESCE(m.created_at, s.created_at)
           ) AS updated_at
      FROM memberships AS m
      FULL OUTER JOIN scim_users AS s
        ON s.tenant_id = m.tenant_id
       AND s.space_id = m.space_id
       AND s.user_id = m.user_id
      JOIN users AS u ON u.id = COALESCE(m.user_id, s.user_id)
";

/// Lists every active member and retained inactive SCIM identity in one space.
pub async fn list(tx: &mut TenantTx<'_>, space_id: SpaceId) -> Result<Vec<ScimUserRow>> {
    let tenant_id = tx.tenant_id();
    let sql = format!(
        "{SCIM_USER_SELECT}
          WHERE COALESCE(m.tenant_id, s.tenant_id) = $1
            AND COALESCE(m.space_id, s.space_id) = $2
          ORDER BY updated_at DESC, user_id"
    );
    let rows = sqlx::query_as::<_, ScimUserRow>(&sql)
        .bind(tenant_id.into_inner())
        .bind(space_id.into_inner())
        .fetch_all(tx.conn())
        .await?;
    Ok(rows)
}

/// Loads one member or inactive SCIM identity.
pub async fn get(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
) -> Result<Option<ScimUserRow>> {
    let tenant_id = tx.tenant_id();
    let sql = format!(
        "{SCIM_USER_SELECT}
          WHERE COALESCE(m.tenant_id, s.tenant_id) = $1
            AND COALESCE(m.space_id, s.space_id) = $2
            AND u.id = $3"
    );
    let row = sqlx::query_as::<_, ScimUserRow>(&sql)
        .bind(tenant_id.into_inner())
        .bind(space_id.into_inner())
        .bind(user_id.into_inner())
        .fetch_optional(tx.conn())
        .await?;
    Ok(row)
}

/// Creates or replaces the SCIM metadata attached to a user.
#[allow(clippy::too_many_arguments)]
pub async fn upsert(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
    external_id: Option<&str>,
    user_name: &str,
    display_name: &str,
    role: Role,
    active: bool,
) -> Result<ScimUserRow> {
    let tenant_id = tx.tenant_id();
    sqlx::query(
        "INSERT INTO scim_users
             (tenant_id, space_id, user_id, external_id, user_name, display_name, role, active)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         ON CONFLICT (tenant_id, space_id, user_id) DO UPDATE
            SET external_id = EXCLUDED.external_id,
                user_name = EXCLUDED.user_name,
                display_name = EXCLUDED.display_name,
                role = EXCLUDED.role,
                active = EXCLUDED.active,
                updated_at = now()",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .bind(external_id)
    .bind(user_name.trim().to_ascii_lowercase())
    .bind(display_name.trim())
    .bind(role.as_db())
    .bind(active)
    .execute(tx.conn())
    .await?;
    get(tx, space_id, user_id)
        .await?
        .ok_or_else(|| crate::StoreError::not_found("scim user", user_id))
}
