//! Global lookup for revocable personal access tokens.

use chrono::{DateTime, Utc};
use lanting_authz::Role;
use lanting_types::{SpaceId, TenantId, UserId};
use uuid::Uuid;

use crate::Store;
use crate::error::{Result, StoreError};
use crate::tx::TenantTx;

/// A stored PAT row.
#[derive(Clone, Debug, PartialEq)]
pub struct PatRow {
    pub id: Uuid,
    pub tenant_id: TenantId,
    pub space_id: SpaceId,
    pub user_id: UserId,
    pub name: String,
    pub role: Role,
    pub scopes: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
}

/// Authenticated PAT principal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatPrincipal {
    pub tenant_id: TenantId,
    pub space_id: SpaceId,
    pub user_id: UserId,
    pub role: Role,
    pub scopes: Vec<String>,
}

impl Store {
    /// Stores a PAT hash and returns the created metadata row.
    #[allow(clippy::too_many_arguments)]
    pub async fn create_pat(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        name: &str,
        token_hash: &str,
        role: Role,
        scopes: &[String],
    ) -> Result<PatRow> {
        let id = Uuid::new_v4();
        let row = sqlx::query(
            "INSERT INTO pat_tokens
                 (id, tenant_id, space_id, user_id, name, token_hash, role, scopes)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
             RETURNING id, tenant_id, space_id, user_id, name, role, scopes, created_at, revoked_at",
        )
        .bind(id)
        .bind(tenant_id.into_inner())
        .bind(space_id.into_inner())
        .bind(user_id.into_inner())
        .bind(name)
        .bind(token_hash)
        .bind(role.as_db())
        .bind(scopes)
        .fetch_one(&self.pool)
        .await?;
        row_to_pat(&row)
    }

    /// Lists PATs of a space, newest first.
    pub async fn list_pats(&self, tenant_id: TenantId, space_id: SpaceId) -> Result<Vec<PatRow>> {
        let rows = sqlx::query(
            "SELECT id, tenant_id, space_id, user_id, name, role, scopes, created_at, revoked_at
               FROM pat_tokens
              WHERE tenant_id = $1 AND space_id = $2
              ORDER BY created_at DESC, id",
        )
        .bind(tenant_id.into_inner())
        .bind(space_id.into_inner())
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(row_to_pat).collect()
    }

    /// Revokes one PAT; repeated revoke is idempotent.
    pub async fn revoke_pat(&self, tenant_id: TenantId, id: Uuid) -> Result<()> {
        let affected = sqlx::query(
            "UPDATE pat_tokens
                SET revoked_at = COALESCE(revoked_at, now())
              WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.into_inner())
        .bind(id)
        .execute(&self.pool)
        .await?
        .rows_affected();
        if affected == 0 {
            return Err(StoreError::not_found("pat", id));
        }
        Ok(())
    }

    /// Looks up a live PAT by its SHA-256 hash.
    pub async fn lookup_pat(&self, token_hash: &str) -> Result<Option<PatPrincipal>> {
        let row = sqlx::query(
            "SELECT tenant_id, space_id, user_id, scopes
               FROM pat_tokens
              WHERE token_hash = $1 AND revoked_at IS NULL",
        )
        .bind(token_hash)
        .fetch_optional(&self.pool)
        .await?;
        use sqlx::Row;
        let Some(row) = row else {
            return Ok(None);
        };
        let tenant_id = TenantId::new(row.try_get("tenant_id")?);
        let space_id = SpaceId::new(row.try_get("space_id")?);
        let user_id = UserId::new(row.try_get("user_id")?);
        let scopes: Vec<String> = row.try_get("scopes")?;

        // `memberships` is protected by RLS, so the live role check must run
        // inside a tenant transaction rather than in the global PAT lookup.
        let mut tx = self.begin_tenant(tenant_id).await?;
        let membership = crate::memberships::get(&mut tx, space_id, user_id).await?;
        tx.commit().await?;
        let Some(membership) = membership else {
            return Ok(None);
        };
        Ok(Some(PatPrincipal {
            tenant_id,
            space_id,
            user_id,
            role: membership.role,
            scopes,
        }))
    }
}

/// Revokes every live PAT belonging to a user in one space.
pub async fn revoke_for_user(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
) -> Result<u64> {
    let tenant_id = tx.tenant_id();
    let affected = sqlx::query(
        "UPDATE pat_tokens
            SET revoked_at = COALESCE(revoked_at, now())
          WHERE tenant_id = $1
            AND space_id = $2
            AND user_id = $3
            AND revoked_at IS NULL",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .execute(tx.conn())
    .await?
    .rows_affected();
    Ok(affected)
}

fn row_to_pat(row: &sqlx::postgres::PgRow) -> Result<PatRow> {
    use sqlx::Row;
    let role: String = row.try_get("role")?;
    let role = Role::from_db(&role)
        .ok_or_else(|| StoreError::Conflict(format!("invalid PAT role {role}")))?;
    Ok(PatRow {
        id: row.try_get("id")?,
        tenant_id: TenantId::new(row.try_get("tenant_id")?),
        space_id: SpaceId::new(row.try_get("space_id")?),
        user_id: UserId::new(row.try_get("user_id")?),
        name: row.try_get("name")?,
        role,
        scopes: row.try_get("scopes")?,
        created_at: row.try_get("created_at")?,
        revoked_at: row.try_get("revoked_at")?,
    })
}
