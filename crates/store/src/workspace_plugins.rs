//! CRUD for server-delivered workspace plugin descriptors.

use lanting_types::SpaceId;
use serde_json::Value;
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::WorkspacePluginRow;
use crate::tx::TenantTx;

const COLUMNS: &str = "
    id, tenant_id, space_id, plugin_id, name, version, description,
    manifest_url, manifest, enabled, created_at, updated_at
";

/// Lists plugins owned by one space.
pub async fn list(tx: &mut TenantTx<'_>, space_id: SpaceId) -> Result<Vec<WorkspacePluginRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, WorkspacePluginRow>(&format!(
        "SELECT {COLUMNS}
           FROM workspace_plugins
          WHERE tenant_id = $1 AND space_id = $2
          ORDER BY name, plugin_id"
    ))
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Loads one plugin by id.
pub async fn get(tx: &mut TenantTx<'_>, id: Uuid) -> Result<WorkspacePluginRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, WorkspacePluginRow>(&format!(
        "SELECT {COLUMNS}
           FROM workspace_plugins
          WHERE tenant_id = $1 AND id = $2"
    ))
    .bind(tenant_id.into_inner())
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("workspace_plugin", id))
}

/// Input fields for creating a workspace plugin.
pub struct NewWorkspacePlugin<'a> {
    pub plugin_id: &'a str,
    pub name: &'a str,
    pub version: &'a str,
    pub description: &'a str,
    pub manifest_url: Option<&'a str>,
    pub manifest: &'a Value,
    pub enabled: bool,
}

/// Creates a plugin descriptor in one space.
pub async fn create(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    input: NewWorkspacePlugin<'_>,
) -> Result<WorkspacePluginRow> {
    let tenant_id = tx.tenant_id();
    let id = Uuid::new_v4();
    let row = sqlx::query_as::<_, WorkspacePluginRow>(&format!(
        "INSERT INTO workspace_plugins
             (id, tenant_id, space_id, plugin_id, name, version, description,
              manifest_url, manifest, enabled)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
         RETURNING {COLUMNS}"
    ))
    .bind(id)
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(input.plugin_id.trim())
    .bind(input.name.trim())
    .bind(input.version.trim())
    .bind(input.description.trim())
    .bind(
        input
            .manifest_url
            .map(str::trim)
            .filter(|value| !value.is_empty()),
    )
    .bind(input.manifest)
    .bind(input.enabled)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Partial update of a workspace plugin.
#[derive(Default)]
pub struct WorkspacePluginPatch<'a> {
    pub plugin_id: Option<&'a str>,
    pub name: Option<&'a str>,
    pub version: Option<&'a str>,
    pub description: Option<&'a str>,
    pub manifest_url: Option<Option<&'a str>>,
    pub manifest: Option<&'a Value>,
    pub enabled: Option<bool>,
}

/// Updates one plugin descriptor.
pub async fn update(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    id: Uuid,
    patch: WorkspacePluginPatch<'_>,
) -> Result<WorkspacePluginRow> {
    let tenant_id = tx.tenant_id();
    let current = get(tx, id).await?;
    if current.space_id != space_id {
        return Err(StoreError::not_found("workspace_plugin", id));
    }
    let manifest_url = match patch.manifest_url {
        Some(value) => value.map(str::trim).filter(|value| !value.is_empty()),
        None => current.manifest_url.as_deref(),
    };
    let manifest = patch.manifest.unwrap_or(&current.manifest);
    let row = sqlx::query_as::<_, WorkspacePluginRow>(&format!(
        "UPDATE workspace_plugins
            SET plugin_id = $4,
                name = $5,
                version = $6,
                description = $7,
                manifest_url = $8,
                manifest = $9,
                enabled = $10,
                updated_at = now()
          WHERE tenant_id = $1 AND space_id = $2 AND id = $3
         RETURNING {COLUMNS}"
    ))
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(id)
    .bind(patch.plugin_id.map(str::trim).unwrap_or(&current.plugin_id))
    .bind(patch.name.map(str::trim).unwrap_or(&current.name))
    .bind(patch.version.map(str::trim).unwrap_or(&current.version))
    .bind(
        patch
            .description
            .map(str::trim)
            .unwrap_or(&current.description),
    )
    .bind(manifest_url)
    .bind(manifest)
    .bind(patch.enabled.unwrap_or(current.enabled))
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Deletes one plugin descriptor.
pub async fn delete(tx: &mut TenantTx<'_>, space_id: SpaceId, id: Uuid) -> Result<()> {
    let tenant_id = tx.tenant_id();
    let changed = sqlx::query(
        "DELETE FROM workspace_plugins
          WHERE tenant_id = $1 AND space_id = $2 AND id = $3",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(id)
    .execute(tx.conn())
    .await?
    .rows_affected();
    if changed == 0 {
        return Err(StoreError::not_found("workspace_plugin", id));
    }
    Ok(())
}
