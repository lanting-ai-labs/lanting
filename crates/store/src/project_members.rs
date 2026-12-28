//! Repository for Project collaborators.

use lanting_types::{ProjectId, SpaceId, UserId};

use crate::error::{Result, StoreError};
use crate::models::ProjectMemberRow;
use crate::tx::TenantTx;

/// Lists the creator as owner plus explicit collaborators.
pub async fn list(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    project_id: ProjectId,
) -> Result<Vec<ProjectMemberRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, ProjectMemberRow>(
        "SELECT u.id AS user_id, u.email, u.display_name, 'owner' AS role, p.created_at
           FROM projects AS p
           JOIN users AS u ON u.id = p.created_by_user_id
          WHERE p.tenant_id = $1 AND p.space_id = $2 AND p.id = $3
         UNION ALL
         SELECT u.id AS user_id, u.email, u.display_name, pm.role, pm.created_at
           FROM project_members AS pm
           JOIN users AS u ON u.id = pm.user_id
          WHERE pm.tenant_id = $1 AND pm.space_id = $2 AND pm.project_id = $3
         ORDER BY CASE role WHEN 'owner' THEN 0 WHEN 'editor' THEN 1 ELSE 2 END,
                  created_at,
                  user_id",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(project_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Adds or updates one collaborator who is already a member of the space.
pub async fn set_role(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    project_id: ProjectId,
    user_id: UserId,
    role: &str,
) -> Result<ProjectMemberRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, ProjectMemberRow>(
        "WITH upserted AS (
             INSERT INTO project_members
                 (tenant_id, space_id, project_id, user_id, role)
             SELECT $1, $2, p.id, m.user_id, $5
               FROM projects AS p
               JOIN memberships AS m
                 ON m.tenant_id = p.tenant_id
                AND m.space_id = p.space_id
                AND m.user_id = $4
              WHERE p.tenant_id = $1
                AND p.space_id = $2
                AND p.id = $3
                AND p.created_by_user_id IS DISTINCT FROM m.user_id
             ON CONFLICT (project_id, user_id)
             DO UPDATE SET role = EXCLUDED.role
             RETURNING user_id, role, created_at
         )
         SELECT u.id AS user_id, u.email, u.display_name, up.role, up.created_at
           FROM upserted AS up
           JOIN users AS u ON u.id = up.user_id",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(project_id.into_inner())
    .bind(user_id.into_inner())
    .bind(role)
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| {
        StoreError::Conflict(
            "collaborator must be another member of the project's space".to_owned(),
        )
    })
}

/// Removes one explicit collaborator.
pub async fn remove(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    project_id: ProjectId,
    user_id: UserId,
) -> Result<()> {
    let tenant_id = tx.tenant_id();
    let deleted = sqlx::query(
        "DELETE FROM project_members
          WHERE tenant_id = $1
            AND space_id = $2
            AND project_id = $3
            AND user_id = $4",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(project_id.into_inner())
    .bind(user_id.into_inner())
    .execute(tx.conn())
    .await?
    .rows_affected();
    if deleted == 0 {
        return Err(StoreError::not_found("project_member", user_id));
    }
    Ok(())
}
