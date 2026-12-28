//! Published Sites backed by Canvas artifacts.

use lanting_types::{SpaceId, UserId};
use uuid::Uuid;

use crate::Store;
use crate::artifacts;
use crate::error::{Result, StoreError};
use crate::models::SiteRow;
use crate::tx::TenantTx;

/// Fields required to publish or update a Site.
#[derive(Clone, Debug)]
pub struct NewSite<'a> {
    /// Space containing the artifact.
    pub space_id: SpaceId,
    /// Source Canvas artifact.
    pub artifact_id: Uuid,
    /// User publishing the site.
    pub created_by_user_id: Option<UserId>,
    /// Public URL slug; retained when updating an existing site.
    pub slug: &'a str,
    /// Optional title override.
    pub title: Option<&'a str>,
    /// Optional description.
    pub description: Option<&'a str>,
}

/// Publishes the current saved artifact as a Site, updating it in place when
/// one already exists for that artifact.
pub async fn publish(tx: &mut TenantTx<'_>, new: NewSite<'_>) -> Result<SiteRow> {
    let artifact = artifacts::get(tx, new.artifact_id).await?;
    if artifact.space_id != new.space_id
        || !artifacts::can_write(tx, new.space_id, new.artifact_id).await?
    {
        return Err(StoreError::not_found("artifact", new.artifact_id));
    }
    let title = new.title.map(str::trim).filter(|value| !value.is_empty());
    let description = new.description.map(str::trim);
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, SiteRow>(
        "INSERT INTO sites
             (id, tenant_id, space_id, artifact_id, created_by_user_id, slug,
              title, description, kind, language, artifact_version, content)
         VALUES ($1, $2, $3, $4, $5, $6, COALESCE($7, $13), COALESCE($8, ''),
                 $9, $10, $11, $12)
         ON CONFLICT (tenant_id, artifact_id) DO UPDATE
            SET title = CASE WHEN $14 THEN EXCLUDED.title ELSE sites.title END,
                description = CASE WHEN $15 THEN EXCLUDED.description ELSE sites.description END,
                kind = EXCLUDED.kind,
                language = EXCLUDED.language,
                artifact_version = EXCLUDED.artifact_version,
                content = EXCLUDED.content,
                published_at = now(),
                updated_at = now()
         RETURNING *",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.artifact_id)
    .bind(new.created_by_user_id.map(UserId::into_inner))
    .bind(new.slug)
    .bind(title)
    .bind(description)
    .bind(&artifact.kind)
    .bind(&artifact.language)
    .bind(artifact.version)
    .bind(&artifact.content)
    .bind(&artifact.title)
    .bind(title.is_some())
    .bind(description.is_some())
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Loads the Site published for one artifact.
pub async fn get_for_artifact(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    artifact_id: Uuid,
) -> Result<Option<SiteRow>> {
    let artifact = artifacts::get(tx, artifact_id).await?;
    if artifact.space_id != space_id {
        return Err(StoreError::not_found("artifact", artifact_id));
    }
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, SiteRow>(
        "SELECT *
           FROM sites
          WHERE tenant_id = $1 AND space_id = $2 AND artifact_id = $3",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(artifact_id)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row)
}

/// Lists Sites of one space, newest update first.
pub async fn list_for_space(tx: &mut TenantTx<'_>, space_id: SpaceId) -> Result<Vec<SiteRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, SiteRow>(
        "SELECT s.*
           FROM sites AS s
           JOIN artifacts AS a
             ON a.tenant_id = s.tenant_id
            AND a.id = s.artifact_id
          WHERE s.tenant_id = $1 AND s.space_id = $2
          ORDER BY s.updated_at DESC, s.id",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Unpublishes the Site for one artifact.
pub async fn unpublish(tx: &mut TenantTx<'_>, space_id: SpaceId, artifact_id: Uuid) -> Result<()> {
    let artifact = artifacts::get(tx, artifact_id).await?;
    if artifact.space_id != space_id || !artifacts::can_write(tx, space_id, artifact_id).await? {
        return Err(StoreError::not_found("artifact", artifact_id));
    }
    let tenant_id = tx.tenant_id();
    let deleted = sqlx::query(
        "DELETE FROM sites
          WHERE tenant_id = $1 AND space_id = $2 AND artifact_id = $3",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(artifact_id)
    .execute(tx.conn())
    .await?
    .rows_affected();
    if deleted == 0 {
        return Err(StoreError::not_found("site", artifact_id));
    }
    Ok(())
}

impl Store {
    /// Resolves a published Site by its public slug.
    pub async fn lookup_site(&self, slug: &str) -> Result<Option<SiteRow>> {
        let row = sqlx::query_as::<_, SiteRow>("SELECT * FROM sites WHERE slug = $1")
            .bind(slug)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row)
    }
}
