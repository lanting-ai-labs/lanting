//! Service-account identities and their revocable access tokens.

use chrono::{DateTime, Utc};
use lanting_authz::Role;
use lanting_types::{SpaceId, TenantId, UserId};
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::{ServiceAccountRow, ServiceAccountTokenRow};
use crate::tx::TenantTx;
use crate::{Store, memberships, users};

/// Authenticated service-account token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceAccountPrincipal {
    pub tenant_id: TenantId,
    pub space_id: SpaceId,
    pub service_account_id: Uuid,
    pub user_id: UserId,
    pub role: Role,
    pub scopes: Vec<String>,
}

/// Fields used to create one service account.
#[derive(Clone, Debug)]
pub struct NewServiceAccount<'a> {
    pub space_id: SpaceId,
    pub name: &'a str,
    pub role: Role,
    pub created_by_user_id: UserId,
}

/// Fields used to create one service-account token.
#[derive(Clone, Debug)]
pub struct NewServiceAccountToken<'a> {
    pub space_id: SpaceId,
    pub service_account_id: Uuid,
    pub name: &'a str,
    pub token_hash: &'a str,
    pub scopes: &'a [String],
    pub expires_at: DateTime<Utc>,
    pub created_by_user_id: UserId,
}

const ACCOUNT_COLUMNS: &str = "
    id, tenant_id, space_id, user_id, name, role, enabled,
    created_by_user_id, created_at, updated_at
";

const TOKEN_COLUMNS: &str = "
    id, tenant_id, space_id, service_account_id, name, scopes, expires_at,
    created_by_user_id, created_at, revoked_at
";

/// Lists service accounts in a space.
pub async fn list(tx: &mut TenantTx<'_>, space_id: SpaceId) -> Result<Vec<ServiceAccountRow>> {
    let rows = sqlx::query_as::<_, ServiceAccountRow>(&format!(
        "SELECT {ACCOUNT_COLUMNS}
           FROM service_accounts
          WHERE tenant_id = $1 AND space_id = $2
          ORDER BY created_at DESC, id"
    ))
    .bind(tx.tenant_id().into_inner())
    .bind(space_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Loads one service account by id.
pub async fn get(tx: &mut TenantTx<'_>, id: Uuid) -> Result<ServiceAccountRow> {
    let row = sqlx::query_as::<_, ServiceAccountRow>(&format!(
        "SELECT {ACCOUNT_COLUMNS}
           FROM service_accounts
          WHERE tenant_id = $1 AND id = $2"
    ))
    .bind(tx.tenant_id().into_inner())
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("service_account", id))
}

/// Creates one service account, its hidden user identity and membership.
pub async fn create(
    tx: &mut TenantTx<'_>,
    new: NewServiceAccount<'_>,
) -> Result<ServiceAccountRow> {
    let tenant_id = tx.tenant_id();
    let id = Uuid::new_v4();
    let user_id = UserId::new(Uuid::new_v4());
    let email = format!("service-{}@service.invalid", user_id);
    sqlx::query(
        "INSERT INTO users (id, email, display_name, is_service_account)
         VALUES ($1, $2, $3, true)",
    )
    .bind(user_id.into_inner())
    .bind(email)
    .bind(new.name.trim())
    .execute(tx.conn())
    .await?;
    memberships::upsert(tx, new.space_id, user_id, new.role).await?;
    sqlx::query(
        "INSERT INTO service_accounts
             (id, tenant_id, space_id, user_id, name, role, created_by_user_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(id)
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(user_id.into_inner())
    .bind(new.name.trim())
    .bind(new.role.as_db())
    .bind(new.created_by_user_id.into_inner())
    .execute(tx.conn())
    .await?;
    get(tx, id).await
}

/// Enables or disables one service account. Disabling revokes all live tokens.
pub async fn set_enabled(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    enabled: bool,
) -> Result<ServiceAccountRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, ServiceAccountRow>(&format!(
        "UPDATE service_accounts
            SET enabled = $3, updated_at = now()
          WHERE tenant_id = $1 AND id = $2
        RETURNING {ACCOUNT_COLUMNS}"
    ))
    .bind(tenant_id.into_inner())
    .bind(id)
    .bind(enabled)
    .fetch_optional(tx.conn())
    .await?
    .ok_or_else(|| StoreError::not_found("service_account", id))?;
    if !enabled {
        sqlx::query(
            "UPDATE service_account_tokens
                SET revoked_at = COALESCE(revoked_at, now())
              WHERE tenant_id = $1 AND service_account_id = $2 AND revoked_at IS NULL",
        )
        .bind(tenant_id.into_inner())
        .bind(id)
        .execute(tx.conn())
        .await?;
    }
    Ok(row)
}

/// Deletes one service account and its shadow identity, membership and tokens.
pub async fn delete(tx: &mut TenantTx<'_>, id: Uuid) -> Result<()> {
    let row = get(tx, id).await?;
    users::delete(tx, row.user_id).await
}

/// Lists token metadata for one service account.
pub async fn list_tokens(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    service_account_id: Uuid,
) -> Result<Vec<ServiceAccountTokenRow>> {
    let account = get(tx, service_account_id).await?;
    if account.space_id != space_id {
        return Err(StoreError::not_found("service_account", service_account_id));
    }
    let rows = sqlx::query_as::<_, ServiceAccountTokenRow>(&format!(
        "SELECT {TOKEN_COLUMNS}
           FROM service_account_tokens
          WHERE tenant_id = $1 AND space_id = $2 AND service_account_id = $3
          ORDER BY created_at DESC, id"
    ))
    .bind(tx.tenant_id().into_inner())
    .bind(space_id.into_inner())
    .bind(service_account_id)
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Creates one expiring service-account token.
pub async fn create_token(
    tx: &mut TenantTx<'_>,
    new: NewServiceAccountToken<'_>,
) -> Result<ServiceAccountTokenRow> {
    let account = get(tx, new.service_account_id).await?;
    if account.space_id != new.space_id {
        return Err(StoreError::not_found(
            "service_account",
            new.service_account_id,
        ));
    }
    if !account.enabled {
        return Err(StoreError::Conflict(
            "service account is disabled".to_owned(),
        ));
    }
    if !new.scopes.iter().any(|scope| scope == "codex") {
        return Err(StoreError::Conflict(
            "service account tokens require the codex scope".to_owned(),
        ));
    }
    let id = Uuid::new_v4();
    let row = sqlx::query_as::<_, ServiceAccountTokenRow>(&format!(
        "INSERT INTO service_account_tokens
             (id, tenant_id, space_id, service_account_id, name, token_hash,
              scopes, expires_at, created_by_user_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
        RETURNING {TOKEN_COLUMNS}"
    ))
    .bind(id)
    .bind(tx.tenant_id().into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.service_account_id)
    .bind(new.name.trim())
    .bind(new.token_hash)
    .bind(new.scopes)
    .bind(new.expires_at)
    .bind(new.created_by_user_id.into_inner())
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Permanently revokes one service-account token.
pub async fn revoke_token(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    service_account_id: Uuid,
    token_id: Uuid,
) -> Result<ServiceAccountTokenRow> {
    let account = get(tx, service_account_id).await?;
    if account.space_id != space_id {
        return Err(StoreError::not_found("service_account", service_account_id));
    }
    let row = sqlx::query_as::<_, ServiceAccountTokenRow>(&format!(
        "UPDATE service_account_tokens
            SET revoked_at = COALESCE(revoked_at, now())
          WHERE tenant_id = $1
            AND space_id = $2
            AND service_account_id = $3
            AND id = $4
        RETURNING {TOKEN_COLUMNS}"
    ))
    .bind(tx.tenant_id().into_inner())
    .bind(space_id.into_inner())
    .bind(service_account_id)
    .bind(token_id)
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("service_account_token", token_id))
}

impl Store {
    /// Resolves a live service-account token hash before the tenant is known.
    pub async fn lookup_service_account_token(
        &self,
        token_hash: &str,
    ) -> Result<Option<ServiceAccountPrincipal>> {
        use sqlx::Row;

        let row = sqlx::query(
            "SELECT tenant_id, space_id, service_account_id, scopes
               FROM service_account_tokens
              WHERE token_hash = $1
                AND revoked_at IS NULL
                AND expires_at > now()",
        )
        .bind(token_hash)
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let tenant_id = TenantId::new(row.try_get("tenant_id")?);
        let space_id = SpaceId::new(row.try_get("space_id")?);
        let service_account_id: Uuid = row.try_get("service_account_id")?;
        let scopes: Vec<String> = row.try_get("scopes")?;
        if !scopes.iter().any(|scope| scope == "codex") {
            return Ok(None);
        }

        let mut tx = self.begin_tenant(tenant_id).await?;
        let account = sqlx::query_as::<_, ServiceAccountRow>(&format!(
            "SELECT {ACCOUNT_COLUMNS}
               FROM service_accounts
              WHERE tenant_id = $1 AND id = $2"
        ))
        .bind(tenant_id.into_inner())
        .bind(service_account_id)
        .fetch_optional(tx.conn())
        .await?;
        let Some(account) =
            account.filter(|account| account.enabled && account.space_id == space_id)
        else {
            tx.commit().await?;
            return Ok(None);
        };
        let membership = memberships::get(&mut tx, space_id, account.user_id).await?;
        tx.commit().await?;
        let Some(membership) = membership else {
            return Ok(None);
        };
        Ok(Some(ServiceAccountPrincipal {
            tenant_id,
            space_id,
            service_account_id,
            user_id: account.user_id,
            role: membership.role,
            scopes,
        }))
    }
}
