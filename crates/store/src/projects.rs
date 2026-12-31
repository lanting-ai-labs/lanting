//! Repository for `projects`.
//!
//! A project groups sessions and carries the instructions and default model
//! that apply to them. Every statement filters on `tenant_id` in addition to
//! relying on row level security, like the other repositories.

use lanting_authz::Role;
use lanting_types::{ProjectId, SpaceId, UserId};
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::ProjectRow;
use crate::tx::TenantTx;

/// The maximum number of projects a single [`list`] call returns.
pub const MAX_LIST_LIMIT: i64 = 200;

/// Fields required to create a project.
#[derive(Clone, Debug)]
pub struct NewProject<'a> {
    /// Space the project lives in.
    pub space_id: SpaceId,
    /// Human readable name.
    pub name: &'a str,
    /// System instructions applied to sessions of the project.
    pub instructions: &'a str,
    /// Default model for runs started in the project.
    pub default_model: Option<&'a str>,
    /// Optional shared repository URL associated with the project.
    pub repository_url: Option<&'a str>,
    /// `space` or `private`.
    pub visibility: &'a str,
    /// User creating the project.
    pub created_by_user_id: Option<UserId>,
}

/// A partial update of a project.
///
/// `None` leaves a field untouched. `default_model` is doubly optional so the
/// caller can tell "do not change the model" (`None`) from "clear the model"
/// (`Some(None)`).
#[derive(Clone, Debug, Default)]
pub struct ProjectUpdate {
    /// New name.
    pub name: Option<String>,
    /// New instructions.
    pub instructions: Option<String>,
    /// New default model; `Some(None)` clears it.
    pub default_model: Option<Option<String>>,
    /// New repository URL; `Some(None)` clears it.
    pub repository_url: Option<Option<String>>,
    /// New visibility.
    pub visibility: Option<String>,
}

/// Creates a project in the tenant of `tx` and returns the stored row.
pub async fn create(tx: &mut TenantTx<'_>, new: NewProject<'_>) -> Result<ProjectRow> {
    let id = ProjectId::new(Uuid::new_v4());
    let tenant_id = tx.tenant_id();

    let row = sqlx::query_as::<_, ProjectRow>(
        "INSERT INTO projects
             (id, tenant_id, space_id, name, instructions, default_model,
              repository_url, visibility, created_by_user_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
         RETURNING *",
    )
    .bind(id.into_inner())
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.name)
    .bind(new.instructions)
    .bind(new.default_model)
    .bind(new.repository_url)
    .bind(new.visibility)
    .bind(new.created_by_user_id.map(UserId::into_inner))
    .fetch_one(tx.conn())
    .await?;

    Ok(row)
}

/// Loads a project by id, or [`StoreError::NotFound`] when it does not exist
/// in this tenant.
pub async fn get(tx: &mut TenantTx<'_>, id: ProjectId) -> Result<ProjectRow> {
    let tenant_id = tx.tenant_id();

    let row =
        sqlx::query_as::<_, ProjectRow>("SELECT * FROM projects WHERE tenant_id = $1 AND id = $2")
            .bind(tenant_id.into_inner())
            .bind(id.into_inner())
            .fetch_optional(tx.conn())
            .await?;

    row.ok_or_else(|| StoreError::not_found("project", id))
}

/// Lists the projects of the tenant, newest first.
///
/// `space_id` narrows the list to one space; `limit` is clamped to
/// `1..=MAX_LIST_LIMIT`.
pub async fn list(
    tx: &mut TenantTx<'_>,
    space_id: Option<SpaceId>,
    limit: i64,
) -> Result<Vec<ProjectRow>> {
    let tenant_id = tx.tenant_id();
    let limit = limit.clamp(1, MAX_LIST_LIMIT);

    let rows = sqlx::query_as::<_, ProjectRow>(
        "SELECT * FROM projects
          WHERE tenant_id = $1
            AND ($2::uuid IS NULL OR space_id = $2)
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

/// Applies `patch` to a project and returns the stored row.
///
/// A project that does not exist in this tenant yields
/// [`StoreError::NotFound`].
pub async fn update(
    tx: &mut TenantTx<'_>,
    id: ProjectId,
    patch: ProjectUpdate,
) -> Result<ProjectRow> {
    let tenant_id = tx.tenant_id();
    let (set_default_model, default_model) = match &patch.default_model {
        Some(value) => (true, value.as_deref()),
        None => (false, None),
    };
    let (set_repository_url, repository_url) = match &patch.repository_url {
        Some(value) => (true, value.as_deref()),
        None => (false, None),
    };

    let row = sqlx::query_as::<_, ProjectRow>(
        "UPDATE projects
            SET name = COALESCE($3, name),
                instructions = COALESCE($4, instructions),
                default_model = CASE WHEN $5 THEN $6 ELSE default_model END,
                repository_url = CASE WHEN $7 THEN $8 ELSE repository_url END,
                visibility = COALESCE($9, visibility)
          WHERE tenant_id = $1 AND id = $2
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(id.into_inner())
    .bind(patch.name.as_deref())
    .bind(patch.instructions.as_deref())
    .bind(set_default_model)
    .bind(default_model)
    .bind(set_repository_url)
    .bind(repository_url)
    .bind(patch.visibility.as_deref())
    .fetch_optional(tx.conn())
    .await?;

    row.ok_or_else(|| StoreError::not_found("project", id))
}

/// Returns the caller's effective role on a project.
pub async fn access_role(
    tx: &mut TenantTx<'_>,
    project: &ProjectRow,
    user_id: UserId,
    space_role: Role,
) -> Result<String> {
    if matches!(space_role, Role::Owner | Role::Admin)
        || project.created_by_user_id == Some(user_id)
    {
        return Ok("owner".to_owned());
    }
    if project.visibility == "space" {
        return Ok(if space_role == Role::Viewer {
            "viewer".to_owned()
        } else {
            "editor".to_owned()
        });
    }
    let tenant_id = tx.tenant_id();
    let role = sqlx::query_scalar::<_, String>(
        "SELECT role
           FROM project_members
          WHERE tenant_id = $1 AND project_id = $2 AND user_id = $3",
    )
    .bind(tenant_id.into_inner())
    .bind(project.id.into_inner())
    .bind(user_id.into_inner())
    .fetch_optional(tx.conn())
    .await?;
    role.ok_or_else(|| StoreError::not_found("project", project.id))
}

/// Deletes a project; sessions that referenced it keep existing with
/// `project_id = NULL` (`ON DELETE SET NULL`).
///
/// Returns [`StoreError::NotFound`] when the project does not exist in this
/// tenant.
pub async fn delete(tx: &mut TenantTx<'_>, id: ProjectId) -> Result<()> {
    let tenant_id = tx.tenant_id();

    // Project files belong to the project: remove their documents before the
    // project's collections cascade away, so they never resurface space-wide.
    sqlx::query(
        "DELETE FROM documents
          WHERE tenant_id = $1
            AND collection_id IN (
                SELECT id FROM collections
                 WHERE tenant_id = $1 AND project_id = $2
            )",
    )
    .bind(tenant_id.into_inner())
    .bind(id.into_inner())
    .execute(tx.conn())
    .await?;

    let deleted = sqlx::query("DELETE FROM projects WHERE tenant_id = $1 AND id = $2")
        .bind(tenant_id.into_inner())
        .bind(id.into_inner())
        .execute(tx.conn())
        .await?
        .rows_affected();

    if deleted == 0 {
        return Err(StoreError::not_found("project", id));
    }

    Ok(())
}
