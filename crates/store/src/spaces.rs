//! Repository for `spaces`.

use lanting_types::SpaceId;
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::SpaceRow;
use crate::tx::TenantTx;

/// Creates a space in the tenant of `tx` and returns the stored row.
pub async fn create(tx: &mut TenantTx<'_>, name: &str) -> Result<SpaceRow> {
    create_with(tx, name, "", None, true).await
}

/// Creates a space with its basic information and optional parent.
pub async fn create_with(
    tx: &mut TenantTx<'_>,
    name: &str,
    description: &str,
    parent_space_id: Option<SpaceId>,
    inherit_from_parent: bool,
) -> Result<SpaceRow> {
    let id = SpaceId::new(Uuid::new_v4());
    let tenant_id = tx.tenant_id();
    let name = name.trim();
    if name.is_empty() {
        return Err(StoreError::Conflict("space name is empty".to_owned()));
    }
    let description = description.trim();
    if description.chars().count() > 2000 {
        return Err(StoreError::Conflict(
            "space description must be at most 2000 characters".to_owned(),
        ));
    }
    if let Some(parent) = parent_space_id {
        validate_parent(tx, id, parent).await?;
    }

    let row = sqlx::query_as::<_, SpaceRow>(
        "INSERT INTO spaces
             (id, tenant_id, name, description, parent_space_id, inherit_from_parent)
         VALUES ($1, $2, $3, $4, $5, $6)
         RETURNING *",
    )
    .bind(id.into_inner())
    .bind(tenant_id.into_inner())
    .bind(name)
    .bind(description)
    .bind(parent_space_id.map(|value| value.into_inner()))
    .bind(inherit_from_parent)
    .fetch_one(tx.conn())
    .await?;

    Ok(row)
}

/// Ensures `parent` exists in the tenant and does not create a hierarchy cycle.
async fn validate_parent(tx: &mut TenantTx<'_>, space_id: SpaceId, parent: SpaceId) -> Result<()> {
    if parent == space_id {
        return Err(StoreError::Conflict(
            "a space cannot be its own parent".to_owned(),
        ));
    }
    let parent_row = get(tx, parent).await?;
    if space_id.into_inner() == parent_row.id.into_inner() {
        return Err(StoreError::Conflict(
            "a space cannot be its own parent".to_owned(),
        ));
    }
    // If `space_id` is an ancestor of `parent`, linking would create a cycle.
    let chain = ancestors(tx, parent).await?;
    if chain.iter().any(|row| row.id == space_id) {
        return Err(StoreError::Conflict(
            "space hierarchy cannot contain a cycle".to_owned(),
        ));
    }
    Ok(())
}

/// Returns the ancestor chain of a space, root first and the space last.
pub async fn ancestors(tx: &mut TenantTx<'_>, space_id: SpaceId) -> Result<Vec<SpaceRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, SpaceRow>(
        "WITH RECURSIVE chain AS (
             SELECT id, tenant_id, name, description, parent_space_id,
                    inherit_from_parent, created_at, 0 AS depth
               FROM spaces
              WHERE tenant_id = $1 AND id = $2
             UNION ALL
             SELECT s.id, s.tenant_id, s.name, s.description, s.parent_space_id,
                    s.inherit_from_parent, s.created_at, c.depth + 1
               FROM spaces AS s
               JOIN chain AS c ON s.id = c.parent_space_id
              WHERE s.tenant_id = $1 AND c.depth < 32
         )
         SELECT id, tenant_id, name, description, parent_space_id,
                inherit_from_parent, created_at
           FROM chain
          ORDER BY depth DESC",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    if rows.is_empty() {
        return Err(StoreError::not_found("space", space_id));
    }
    Ok(rows)
}

/// Loads a space by id, or [`StoreError::NotFound`] when it does not exist in
/// this tenant.
pub async fn get(tx: &mut TenantTx<'_>, id: SpaceId) -> Result<SpaceRow> {
    let tenant_id = tx.tenant_id();

    let row =
        sqlx::query_as::<_, SpaceRow>("SELECT * FROM spaces WHERE tenant_id = $1 AND id = $2")
            .bind(tenant_id.into_inner())
            .bind(id.into_inner())
            .fetch_optional(tx.conn())
            .await?;

    row.ok_or_else(|| StoreError::not_found("space", id))
}

/// Lists all spaces of the current tenant.
pub async fn list(tx: &mut TenantTx<'_>) -> Result<Vec<SpaceRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, SpaceRow>(
        "SELECT *
           FROM spaces
          WHERE tenant_id = $1
          ORDER BY name, id",
    )
    .bind(tenant_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Renames a space.
pub async fn update(tx: &mut TenantTx<'_>, id: SpaceId, name: &str) -> Result<SpaceRow> {
    update_details(tx, id, name, None, None, None).await
}

/// Updates a space's basic information and hierarchy.
pub async fn update_details(
    tx: &mut TenantTx<'_>,
    id: SpaceId,
    name: &str,
    description: Option<&str>,
    parent_space_id: Option<Option<SpaceId>>,
    inherit_from_parent: Option<bool>,
) -> Result<SpaceRow> {
    let tenant_id = tx.tenant_id();
    let current = get(tx, id).await?;
    let name = name.trim();
    if name.is_empty() {
        return Err(StoreError::Conflict("space name is empty".to_owned()));
    }
    let description = description.map(str::trim).unwrap_or(&current.description);
    if description.chars().count() > 2000 {
        return Err(StoreError::Conflict(
            "space description must be at most 2000 characters".to_owned(),
        ));
    }
    let parent = parent_space_id.unwrap_or(current.parent_space_id);
    if let Some(parent) = parent {
        validate_parent(tx, id, parent).await?;
    }
    let inherit = inherit_from_parent.unwrap_or(current.inherit_from_parent);
    let row = sqlx::query_as::<_, SpaceRow>(
        "UPDATE spaces
            SET name = $3,
                description = $4,
                parent_space_id = $5,
                inherit_from_parent = $6
          WHERE tenant_id = $1 AND id = $2
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(id.into_inner())
    .bind(name)
    .bind(description)
    .bind(parent.map(|value| value.into_inner()))
    .bind(inherit)
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("space", id))
}

/// Deletes a space and all tenant-scoped data that cascades from it.
pub async fn delete(tx: &mut TenantTx<'_>, id: SpaceId) -> Result<()> {
    let tenant_id = tx.tenant_id();
    let changed = sqlx::query("DELETE FROM spaces WHERE tenant_id = $1 AND id = $2")
        .bind(tenant_id.into_inner())
        .bind(id.into_inner())
        .execute(tx.conn())
        .await?
        .rows_affected();
    if changed == 0 {
        return Err(StoreError::not_found("space", id));
    }
    Ok(())
}
