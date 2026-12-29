//! Public account profiles and selected published Sites.

use lanting_types::UserId;
use uuid::Uuid;

use crate::Store;
use crate::error::{Result, StoreError};
use crate::models::{PublicProfileRow, PublicProfileSiteRow};
use crate::tx::TenantTx;

/// Loads one public profile configuration.
pub async fn get(tx: &mut TenantTx<'_>, user_id: UserId) -> Result<Option<PublicProfileRow>> {
    sqlx::query_as::<_, PublicProfileRow>(
        "SELECT user_id, slug, bio, is_public, created_at, updated_at
           FROM public_profiles
          WHERE user_id = $1",
    )
    .bind(user_id.into_inner())
    .fetch_optional(tx.conn())
    .await
    .map_err(Into::into)
}

/// Creates or updates the caller's public profile.
pub async fn upsert(
    tx: &mut TenantTx<'_>,
    user_id: UserId,
    slug: &str,
    bio: &str,
    is_public: bool,
) -> Result<PublicProfileRow> {
    let conflict = sqlx::query_scalar::<_, Uuid>(
        "SELECT user_id
           FROM public_profiles
          WHERE slug = $1 AND user_id <> $2",
    )
    .bind(slug)
    .bind(user_id.into_inner())
    .fetch_optional(tx.conn())
    .await?;
    if conflict.is_some() {
        return Err(StoreError::Conflict(
            "public profile slug is already in use".to_owned(),
        ));
    }
    let row = sqlx::query_as::<_, PublicProfileRow>(
        "INSERT INTO public_profiles (user_id, slug, bio, is_public)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (user_id) DO UPDATE
            SET slug = EXCLUDED.slug,
                bio = EXCLUDED.bio,
                is_public = EXCLUDED.is_public,
                updated_at = now()
         RETURNING user_id, slug, bio, is_public, created_at, updated_at",
    )
    .bind(user_id.into_inner())
    .bind(slug)
    .bind(bio)
    .bind(is_public)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Lists the Sites selected for one profile, in showcase order.
pub async fn list_selected_sites(
    tx: &mut TenantTx<'_>,
    user_id: UserId,
) -> Result<Vec<PublicProfileSiteRow>> {
    let rows = sqlx::query_as::<_, PublicProfileSiteRow>(
        "SELECT s.id AS site_id, s.slug, s.title, s.description, s.kind,
                s.language, s.updated_at
           FROM public_profile_sites AS ps
           JOIN sites AS s ON s.id = ps.site_id
          WHERE ps.user_id = $1
          ORDER BY ps.position ASC, ps.created_at ASC, s.id ASC",
    )
    .bind(user_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Lists every currently published Site owned by one user.
pub async fn list_owned_sites(
    tx: &mut TenantTx<'_>,
    user_id: UserId,
) -> Result<Vec<PublicProfileSiteRow>> {
    let rows = sqlx::query_as::<_, PublicProfileSiteRow>(
        "SELECT id AS site_id, slug, title, description, kind, language, updated_at
           FROM sites
          WHERE created_by_user_id = $1
          ORDER BY updated_at DESC, id ASC",
    )
    .bind(user_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Adds one owned Site to a configured public profile.
pub async fn add_site(tx: &mut TenantTx<'_>, user_id: UserId, site_id: Uuid) -> Result<()> {
    let profile_exists = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM public_profiles WHERE user_id = $1)",
    )
    .bind(user_id.into_inner())
    .fetch_one(tx.conn())
    .await?;
    if !profile_exists {
        return Err(StoreError::Conflict(
            "save the public profile before selecting Sites".to_owned(),
        ));
    }
    let owner =
        sqlx::query_scalar::<_, Option<Uuid>>("SELECT created_by_user_id FROM sites WHERE id = $1")
            .bind(site_id)
            .fetch_optional(tx.conn())
            .await?
            .flatten();
    if owner != Some(user_id.into_inner()) {
        return Err(StoreError::not_found("site", site_id));
    }
    let position = sqlx::query_scalar::<_, i32>(
        "SELECT COALESCE(MAX(position) + 1, 0)
           FROM public_profile_sites
          WHERE user_id = $1",
    )
    .bind(user_id.into_inner())
    .fetch_one(tx.conn())
    .await?;
    sqlx::query(
        "INSERT INTO public_profile_sites (user_id, site_id, position)
         VALUES ($1, $2, $3)
         ON CONFLICT (user_id, site_id) DO NOTHING",
    )
    .bind(user_id.into_inner())
    .bind(site_id)
    .bind(position)
    .execute(tx.conn())
    .await?;
    sqlx::query(
        "UPDATE public_profiles
            SET updated_at = now()
          WHERE user_id = $1",
    )
    .bind(user_id.into_inner())
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Removes one Site from a public profile showcase.
pub async fn remove_site(tx: &mut TenantTx<'_>, user_id: UserId, site_id: Uuid) -> Result<()> {
    sqlx::query(
        "DELETE FROM public_profile_sites
          WHERE user_id = $1 AND site_id = $2",
    )
    .bind(user_id.into_inner())
    .bind(site_id)
    .execute(tx.conn())
    .await?;
    sqlx::query(
        "UPDATE public_profiles
            SET updated_at = now()
          WHERE user_id = $1",
    )
    .bind(user_id.into_inner())
    .execute(tx.conn())
    .await?;
    Ok(())
}

impl Store {
    /// Resolves one explicitly public profile by slug without tenant context.
    pub async fn lookup_public_profile(
        &self,
        slug: &str,
    ) -> Result<Option<(PublicProfileRow, String, Vec<PublicProfileSiteRow>)>> {
        let profile = sqlx::query_as::<_, PublicProfileRow>(
            "SELECT p.user_id, p.slug, p.bio, p.is_public, p.created_at, p.updated_at
               FROM public_profiles AS p
               JOIN users AS u ON u.id = p.user_id
              WHERE p.slug = $1 AND p.is_public",
        )
        .bind(slug)
        .fetch_optional(&self.pool)
        .await?;
        let Some(profile) = profile else {
            return Ok(None);
        };
        let display_name =
            sqlx::query_scalar::<_, String>("SELECT display_name FROM users WHERE id = $1")
                .bind(profile.user_id.into_inner())
                .fetch_one(&self.pool)
                .await?;
        let sites = sqlx::query_as::<_, PublicProfileSiteRow>(
            "SELECT s.id AS site_id, s.slug, s.title, s.description, s.kind,
                    s.language, s.updated_at
               FROM public_profile_sites AS ps
               JOIN sites AS s ON s.id = ps.site_id
              WHERE ps.user_id = $1
              ORDER BY ps.position ASC, ps.created_at ASC, s.id ASC",
        )
        .bind(profile.user_id.into_inner())
        .fetch_all(&self.pool)
        .await?;
        Ok(Some((profile, display_name, sites)))
    }
}
