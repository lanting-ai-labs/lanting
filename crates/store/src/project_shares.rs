//! Revocable public links for Project templates.

use chrono::{DateTime, Utc};
use lanting_types::{ProjectId, SpaceId, UserId};
use uuid::Uuid;

use crate::Store;
use crate::error::{Result, StoreError};
use crate::models::ProjectShareRow;
use crate::tx::TenantTx;

/// Maximum number of session titles and file names in a public snapshot.
pub const MAX_SNAPSHOT_ITEMS: i64 = 100;

/// Fields required to create a Project share link.
#[derive(Clone, Debug)]
pub struct NewProjectShare<'a> {
    /// Space containing the Project.
    pub space_id: SpaceId,
    /// Project to share.
    pub project_id: ProjectId,
    /// User creating the link.
    pub created_by_user_id: Option<UserId>,
    /// SHA-256 hex digest of the public token.
    pub token_hash: &'a str,
    /// Optional expiry.
    pub expires_at: Option<DateTime<Utc>>,
}

/// A privacy-filtered snapshot shown behind a Project share token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectShareSnapshot {
    /// Project name.
    pub name: String,
    /// Project instructions, intentionally shared for template import.
    pub instructions: String,
    /// Default model, when one is selected.
    pub default_model: Option<String>,
    /// Titles of non-temporary root sessions in the Project.
    pub session_titles: Vec<String>,
    /// Names of documents filed in the Project's collections.
    pub file_names: Vec<String>,
}

/// Creates a share link after confirming the Project belongs to the space.
pub async fn create(tx: &mut TenantTx<'_>, new: NewProjectShare<'_>) -> Result<ProjectShareRow> {
    let tenant_id = tx.tenant_id();
    let exists = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (
             SELECT 1
               FROM projects
              WHERE tenant_id = $1
                AND space_id = $2
                AND id = $3
                AND app_project_write_access(id, visibility, created_by_user_id)
         )",
    )
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.project_id.into_inner())
    .fetch_one(tx.conn())
    .await?;
    if !exists {
        return Err(StoreError::not_found("project", new.project_id));
    }

    let row = sqlx::query_as::<_, ProjectShareRow>(
        "INSERT INTO project_shares
             (id, tenant_id, space_id, project_id, created_by_user_id, token_hash, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         RETURNING *",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.project_id.into_inner())
    .bind(new.created_by_user_id.map(UserId::into_inner))
    .bind(new.token_hash)
    .bind(new.expires_at)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Lists share metadata for one Project, newest first.
pub async fn list_for_project(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    project_id: ProjectId,
) -> Result<Vec<ProjectShareRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, ProjectShareRow>(
        "SELECT *
           FROM project_shares
          WHERE tenant_id = $1 AND space_id = $2 AND project_id = $3
          ORDER BY created_at DESC, id",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(project_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Revokes one share link; repeated revocation is idempotent.
pub async fn revoke(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    share_id: Uuid,
) -> Result<ProjectShareRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, ProjectShareRow>(
        "UPDATE project_shares
            SET revoked_at = COALESCE(revoked_at, now())
          WHERE tenant_id = $1
            AND space_id = $2
            AND id = $3
            AND EXISTS (
                SELECT 1
                  FROM projects AS p
                 WHERE p.tenant_id = project_shares.tenant_id
                   AND p.space_id = project_shares.space_id
                   AND p.id = project_shares.project_id
                   AND app_project_write_access(
                       p.id, p.visibility, p.created_by_user_id
                   )
            )
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(share_id)
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("project_share", share_id))
}

/// Builds the privacy-filtered public snapshot for a Project in one space.
pub async fn snapshot(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    project_id: ProjectId,
) -> Result<Option<ProjectShareSnapshot>> {
    let tenant_id = tx.tenant_id();
    let project = sqlx::query_as::<_, (String, String, Option<String>)>(
        "SELECT name, instructions, default_model
           FROM projects
          WHERE tenant_id = $1 AND space_id = $2 AND id = $3",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(project_id.into_inner())
    .fetch_optional(tx.conn())
    .await?;
    let Some((name, instructions, default_model)) = project else {
        return Ok(None);
    };

    let session_titles = sqlx::query_scalar::<_, String>(
        "SELECT title
           FROM sessions
          WHERE tenant_id = $1
            AND space_id = $2
            AND project_id = $3
            AND NOT temporary
            AND NOT locked
            AND parent_session_id IS NULL
          ORDER BY updated_at DESC, id
          LIMIT $4",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(project_id.into_inner())
    .bind(MAX_SNAPSHOT_ITEMS)
    .fetch_all(tx.conn())
    .await?;

    let file_names = sqlx::query_scalar::<_, String>(
        "SELECT documents.name
           FROM documents
           JOIN collections AS col
             ON col.id = documents.collection_id
            AND col.tenant_id = documents.tenant_id
          WHERE documents.tenant_id = $1
            AND documents.space_id = $2
            AND col.project_id = $3
          GROUP BY documents.name
          ORDER BY max(documents.created_at) DESC, documents.name
          LIMIT $4",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(project_id.into_inner())
    .bind(MAX_SNAPSHOT_ITEMS)
    .fetch_all(tx.conn())
    .await?;

    Ok(Some(ProjectShareSnapshot {
        name,
        instructions,
        default_model,
        session_titles,
        file_names,
    }))
}

impl Store {
    /// Resolves an active public Project share by token hash.
    pub async fn lookup_project_share(&self, token_hash: &str) -> Result<Option<ProjectShareRow>> {
        let row = sqlx::query_as::<_, ProjectShareRow>(
            "SELECT *
               FROM project_shares
              WHERE token_hash = $1
                AND revoked_at IS NULL
                AND (expires_at IS NULL OR expires_at > now())",
        )
        .bind(token_hash)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row)
    }
}
