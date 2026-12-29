//! Verified workspace email domains and auto-join lookup.

use lanting_authz::Role;
use lanting_types::{SpaceId, UserId};
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::WorkspaceDomainRow;
use crate::tx::TenantTx;

const COLUMNS: &str = "
    id,
    tenant_id,
    space_id,
    domain,
    verification_token,
    auto_join_role,
    created_by_user_id,
    verified_at,
    created_at,
    updated_at
";

/// Fields required to configure a workspace domain.
#[derive(Clone, Debug)]
pub struct NewWorkspaceDomain<'a> {
    /// Workspace joined by matching emails after verification.
    pub space_id: SpaceId,
    /// Normalized lowercase domain.
    pub domain: &'a str,
    /// Role granted by automatic joining.
    pub auto_join_role: Role,
    /// Administrator creating the configuration.
    pub created_by_user_id: UserId,
}

/// Lists the domains configured for one workspace.
pub async fn list(tx: &mut TenantTx<'_>, space_id: SpaceId) -> Result<Vec<WorkspaceDomainRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, WorkspaceDomainRow>(&format!(
        "SELECT {COLUMNS}
           FROM workspace_domains
          WHERE tenant_id = $1 AND space_id = $2
          ORDER BY created_at DESC, id"
    ))
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Loads one domain inside a workspace.
pub async fn get(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    id: Uuid,
) -> Result<Option<WorkspaceDomainRow>> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, WorkspaceDomainRow>(&format!(
        "SELECT {COLUMNS}
           FROM workspace_domains
          WHERE tenant_id = $1 AND space_id = $2 AND id = $3"
    ))
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row)
}

/// Creates a pending domain configuration.
pub async fn create(
    tx: &mut TenantTx<'_>,
    new: NewWorkspaceDomain<'_>,
) -> Result<WorkspaceDomainRow> {
    if !matches!(new.auto_join_role, Role::Member | Role::Viewer) {
        return Err(StoreError::Conflict(
            "auto-join role must be member or viewer".to_owned(),
        ));
    }
    let tenant_id = tx.tenant_id();
    let existing: Option<Uuid> = sqlx::query_scalar(
        "SELECT id
           FROM workspace_domains
          WHERE tenant_id = $1 AND domain = $2",
    )
    .bind(tenant_id.into_inner())
    .bind(new.domain)
    .fetch_optional(tx.conn())
    .await?;
    if existing.is_some() {
        return Err(StoreError::Conflict(
            "domain is already configured in this tenant".to_owned(),
        ));
    }
    let token = format!("lanting-verify-{:032x}", Uuid::new_v4().as_u128());
    let row = sqlx::query_as::<_, WorkspaceDomainRow>(&format!(
        "INSERT INTO workspace_domains
             (id, tenant_id, space_id, domain, verification_token,
              auto_join_role, created_by_user_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         RETURNING {COLUMNS}"
    ))
    .bind(Uuid::new_v4())
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.domain)
    .bind(&token)
    .bind(new.auto_join_role.as_db())
    .bind(new.created_by_user_id.into_inner())
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Marks a pending domain as verified, clearing its one-time TXT token.
pub async fn mark_verified(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    id: Uuid,
    token: &str,
) -> Result<WorkspaceDomainRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, WorkspaceDomainRow>(&format!(
        "UPDATE workspace_domains
            SET verified_at = COALESCE(verified_at, now()),
                verification_token = NULL,
                updated_at = CASE WHEN verified_at IS NULL THEN now() ELSE updated_at END
          WHERE tenant_id = $1
            AND space_id = $2
            AND id = $3
            AND (verified_at IS NOT NULL OR verification_token = $4)
         RETURNING {COLUMNS}"
    ))
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(id)
    .bind(token)
    .fetch_optional(tx.conn())
    .await?
    .ok_or_else(|| {
        StoreError::Conflict("workspace domain verification token does not match".to_owned())
    })?;
    Ok(row)
}

/// Deletes one domain configuration.
pub async fn delete(tx: &mut TenantTx<'_>, space_id: SpaceId, id: Uuid) -> Result<()> {
    let tenant_id = tx.tenant_id();
    let changed = sqlx::query(
        "DELETE FROM workspace_domains
          WHERE tenant_id = $1 AND space_id = $2 AND id = $3",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(id)
    .execute(tx.conn())
    .await?
    .rows_affected();
    if changed == 0 {
        return Err(StoreError::not_found("workspace domain", id));
    }
    Ok(())
}

/// Finds the verified domain policy for an email domain.
pub async fn auto_join_candidate(
    tx: &mut TenantTx<'_>,
    domain: &str,
    requested_space: Option<SpaceId>,
) -> Result<Option<WorkspaceDomainRow>> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, WorkspaceDomainRow>(&format!(
        "SELECT {COLUMNS}
           FROM workspace_domains
          WHERE tenant_id = $1
            AND domain = $2
            AND verified_at IS NOT NULL
            AND ($3::uuid IS NULL OR space_id = $3)
          ORDER BY created_at, id
          LIMIT 1"
    ))
    .bind(tenant_id.into_inner())
    .bind(domain)
    .bind(requested_space.map(SpaceId::into_inner))
    .fetch_optional(tx.conn())
    .await?;
    Ok(row)
}
