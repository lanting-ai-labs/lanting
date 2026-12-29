//! Reusable cloud-computer environment profiles.

use std::collections::BTreeMap;

use lanting_types::{SpaceId, UserId};
use sqlx::types::Json;
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::EnvironmentProfileRow;
use crate::tx::TenantTx;

/// Fields required to create one environment profile.
#[derive(Clone, Debug)]
pub struct NewEnvironmentProfile<'a> {
    pub space_id: SpaceId,
    pub name: &'a str,
    pub description: &'a str,
    pub image: &'a str,
    pub cpu_limit: i32,
    pub memory_mb: i32,
    pub install_script: &'a str,
    pub start_script: &'a str,
    pub env_vars: &'a BTreeMap<String, String>,
    pub required_secrets: &'a [String],
    pub network_secrets: &'a [String],
    pub vpn_secret: Option<&'a str>,
    pub allowed_hosts: &'a [String],
    pub published: bool,
    pub visibility: &'a str,
    pub created_by_user_id: UserId,
}

/// Full replacement fields for one environment profile.
#[derive(Clone, Debug)]
pub struct UpdateEnvironmentProfile<'a> {
    pub name: &'a str,
    pub description: &'a str,
    pub image: &'a str,
    pub cpu_limit: i32,
    pub memory_mb: i32,
    pub install_script: &'a str,
    pub start_script: &'a str,
    pub env_vars: &'a BTreeMap<String, String>,
    pub required_secrets: &'a [String],
    pub network_secrets: &'a [String],
    pub vpn_secret: Option<&'a str>,
    pub allowed_hosts: &'a [String],
    pub published: bool,
    pub visibility: &'a str,
}

/// Lists profiles visible to one user, optionally including every profile.
pub async fn list_visible(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
    include_all: bool,
) -> Result<Vec<EnvironmentProfileRow>> {
    let rows = sqlx::query_as::<_, EnvironmentProfileRow>(
        "SELECT *
           FROM environment_profiles
          WHERE tenant_id = $1
            AND space_id = $2
            AND ($4 OR created_by_user_id = $3 OR (published AND visibility = 'space'))
          ORDER BY published DESC, updated_at DESC, id",
    )
    .bind(tx.tenant_id().into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .bind(include_all)
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Loads one environment profile from one space.
pub async fn get(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    id: Uuid,
) -> Result<EnvironmentProfileRow> {
    let row = sqlx::query_as::<_, EnvironmentProfileRow>(
        "SELECT *
           FROM environment_profiles
          WHERE tenant_id = $1 AND space_id = $2 AND id = $3",
    )
    .bind(tx.tenant_id().into_inner())
    .bind(space_id.into_inner())
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("environment_profile", id))
}

/// Creates one environment profile.
pub async fn create(
    tx: &mut TenantTx<'_>,
    new: NewEnvironmentProfile<'_>,
) -> Result<EnvironmentProfileRow> {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO environment_profiles
             (id, tenant_id, space_id, name, description, image, cpu_limit, memory_mb,
              install_script, start_script, env_vars, required_secrets, network_secrets,
              vpn_secret, allowed_hosts, published, visibility, created_by_user_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17,
                 $18)",
    )
    .bind(id)
    .bind(tx.tenant_id().into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.name.trim())
    .bind(new.description.trim())
    .bind(new.image.trim())
    .bind(new.cpu_limit)
    .bind(new.memory_mb)
    .bind(new.install_script.trim())
    .bind(new.start_script.trim())
    .bind(Json(new.env_vars.clone()))
    .bind(new.required_secrets)
    .bind(new.network_secrets)
    .bind(new.vpn_secret)
    .bind(new.allowed_hosts)
    .bind(new.published)
    .bind(new.visibility)
    .bind(new.created_by_user_id.into_inner())
    .execute(tx.conn())
    .await?;
    get(tx, new.space_id, id).await
}

/// Replaces one environment profile in one space.
pub async fn update(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    id: Uuid,
    patch: UpdateEnvironmentProfile<'_>,
) -> Result<EnvironmentProfileRow> {
    let changed = sqlx::query(
        "UPDATE environment_profiles
            SET name = $4,
                description = $5,
                image = $6,
                cpu_limit = $7,
                memory_mb = $8,
                install_script = $9,
                start_script = $10,
                env_vars = $11,
                required_secrets = $12,
                network_secrets = $13,
                vpn_secret = $14,
                allowed_hosts = $15,
                published = $16,
                visibility = $17,
                updated_at = now()
          WHERE tenant_id = $1 AND space_id = $2 AND id = $3",
    )
    .bind(tx.tenant_id().into_inner())
    .bind(space_id.into_inner())
    .bind(id)
    .bind(patch.name.trim())
    .bind(patch.description.trim())
    .bind(patch.image.trim())
    .bind(patch.cpu_limit)
    .bind(patch.memory_mb)
    .bind(patch.install_script.trim())
    .bind(patch.start_script.trim())
    .bind(Json(patch.env_vars.clone()))
    .bind(patch.required_secrets)
    .bind(patch.network_secrets)
    .bind(patch.vpn_secret)
    .bind(patch.allowed_hosts)
    .bind(patch.published)
    .bind(patch.visibility)
    .execute(tx.conn())
    .await?
    .rows_affected();
    if changed == 0 {
        return Err(StoreError::not_found("environment_profile", id));
    }
    get(tx, space_id, id).await
}

/// Deletes one environment profile from one space.
pub async fn delete(tx: &mut TenantTx<'_>, space_id: SpaceId, id: Uuid) -> Result<()> {
    let changed = sqlx::query(
        "DELETE FROM environment_profiles
          WHERE tenant_id = $1 AND space_id = $2 AND id = $3",
    )
    .bind(tx.tenant_id().into_inner())
    .bind(space_id.into_inner())
    .bind(id)
    .execute(tx.conn())
    .await?
    .rows_affected();
    if changed == 0 {
        return Err(StoreError::not_found("environment_profile", id));
    }
    Ok(())
}
