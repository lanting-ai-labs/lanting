//! Public builder profiles and Agent Store creator snapshots.

use lanting_types::UserId;
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::BuilderProfileRow;
use crate::tx::TenantTx;

/// Loads one builder profile.
pub async fn get(tx: &mut TenantTx<'_>, user_id: UserId) -> Result<Option<BuilderProfileRow>> {
    sqlx::query_as::<_, BuilderProfileRow>(
        "SELECT user_id, display_name, website_url, domain, verification_token,
                verified_at, updated_at
           FROM builder_profiles
          WHERE user_id = $1",
    )
    .bind(user_id.into_inner())
    .fetch_optional(tx.conn())
    .await
    .map_err(Into::into)
}

/// Saves a builder profile while preserving verification for the same domain.
pub async fn upsert(
    tx: &mut TenantTx<'_>,
    user_id: UserId,
    display_name: &str,
    website_url: Option<&str>,
    domain: Option<&str>,
) -> Result<BuilderProfileRow> {
    let existing = get(tx, user_id).await?;
    let same_domain = domain.is_some()
        && existing
            .as_ref()
            .and_then(|profile| profile.domain.as_deref())
            == domain;
    let verified_at = same_domain
        .then(|| existing.as_ref().and_then(|profile| profile.verified_at))
        .flatten();
    let verification_token = if domain.is_none() || verified_at.is_some() {
        None
    } else if same_domain {
        existing
            .as_ref()
            .and_then(|profile| profile.verification_token.clone())
            .or_else(|| domain.map(|_| new_verification_token()))
    } else {
        domain.map(|_| new_verification_token())
    };
    let row = sqlx::query_as::<_, BuilderProfileRow>(
        "INSERT INTO builder_profiles
             (user_id, display_name, website_url, domain, verification_token, verified_at)
         VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (user_id) DO UPDATE
            SET display_name = EXCLUDED.display_name,
                website_url = EXCLUDED.website_url,
                domain = EXCLUDED.domain,
                verification_token = EXCLUDED.verification_token,
                verified_at = EXCLUDED.verified_at,
                updated_at = now()
         RETURNING user_id, display_name, website_url, domain, verification_token,
                   verified_at, updated_at",
    )
    .bind(user_id.into_inner())
    .bind(display_name)
    .bind(website_url)
    .bind(domain)
    .bind(verification_token.as_deref())
    .bind(verified_at)
    .fetch_one(tx.conn())
    .await?;
    sync_listings(tx, &row).await?;
    Ok(row)
}

/// Marks the stored verification token as verified.
pub async fn mark_verified(
    tx: &mut TenantTx<'_>,
    user_id: UserId,
    token: &str,
) -> Result<BuilderProfileRow> {
    let row = sqlx::query_as::<_, BuilderProfileRow>(
        "UPDATE builder_profiles
            SET verified_at = now(),
                verification_token = NULL,
                updated_at = now()
          WHERE user_id = $1 AND verification_token = $2
         RETURNING user_id, display_name, website_url, domain, verification_token,
                   verified_at, updated_at",
    )
    .bind(user_id.into_inner())
    .bind(token)
    .fetch_optional(tx.conn())
    .await?
    .ok_or_else(|| StoreError::Conflict("builder verification token does not match".to_owned()))?;
    sync_listings(tx, &row).await?;
    Ok(row)
}

async fn sync_listings(tx: &mut TenantTx<'_>, profile: &BuilderProfileRow) -> Result<()> {
    sqlx::query(
        "UPDATE agent_listings
            SET creator_name = $2,
                creator_website = $3,
                creator_domain = $4,
                creator_domain_verified = $5,
                updated_at = now()
          WHERE created_by_user_id = $1",
    )
    .bind(profile.user_id.into_inner())
    .bind(&profile.display_name)
    .bind(&profile.website_url)
    .bind(&profile.domain)
    .bind(profile.verified_at.is_some())
    .execute(tx.conn())
    .await?;
    Ok(())
}

fn new_verification_token() -> String {
    format!("lanting-verify-{:032x}", Uuid::new_v4().as_u128())
}
