//! Self-hosted administrator password credentials and opaque login sessions.

use argon2::password_hash::{
    Error as PasswordHashError, PasswordHash, PasswordHasher, PasswordVerifier, SaltString,
};
use argon2::{Algorithm, Argon2, Params, Version};
use chrono::{DateTime, Duration, Utc};
use lanting_authz::Role;
use lanting_types::{SpaceId, TenantId, UserId};
use rand::RngCore;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::{AuthSessionRow, LocalCredentialRow};
use crate::tx::TenantTx;
use crate::{integrations, memberships, spaces, users};

/// Prefix reserved for password-login bearer tokens.
pub const SESSION_TOKEN_PREFIX: &str = "lanting_session_";
/// Minimum password length for self-hosted local accounts.
pub const MIN_PASSWORD_LEN: usize = 12;
/// Maximum accepted password length.
pub const MAX_PASSWORD_LEN: usize = 256;
/// Password-login session lifetime.
pub const SESSION_TTL_DAYS: i64 = 30;

/// Local account onboarding status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalAuthStatus {
    /// Whether the user must choose a new password before using the workspace.
    pub must_change_password: bool,
    /// Whether the first-login workspace setup wizard has been completed.
    pub setup_completed: bool,
}

impl LocalAuthStatus {
    /// Status for accounts that do not use local password authentication.
    pub const fn external() -> Self {
        Self {
            must_change_password: false,
            setup_completed: true,
        }
    }
}

/// Result of a successful password login.
#[derive(Clone, Debug)]
pub struct LocalLogin {
    /// Opaque bearer token returned to the client once.
    pub token: String,
    /// Session expiry.
    pub expires_at: DateTime<Utc>,
    /// Authenticated user.
    pub user_id: UserId,
    /// Tenant of the local account.
    pub tenant_id: TenantId,
    /// User email.
    pub email: String,
    /// Display name.
    pub display_name: String,
    /// Whether the user must change the initial password.
    pub must_change_password: bool,
    /// Whether the initial workspace setup has been completed.
    pub setup_completed: bool,
}

/// Result of bootstrapping the administrator account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdminBootstrap {
    /// Whether a new local credential was created by this call.
    pub created: bool,
    /// Whether the administrator must change the initial password.
    pub must_change_password: bool,
}

/// Hashes a password with Argon2id and a fresh random salt.
pub fn hash_password(password: &str) -> Result<String> {
    let mut salt_bytes = [0u8; 16];
    rand::rng().fill_bytes(&mut salt_bytes);
    let salt = SaltString::encode_b64(&salt_bytes)
        .map_err(|error| StoreError::Crypto(error.to_string()))?;
    password_argon2()?
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|error| StoreError::Crypto(error.to_string()))
}

/// Verifies a password against a stored Argon2 PHC hash.
pub fn verify_password(password: &str, encoded: &str) -> Result<bool> {
    let parsed =
        PasswordHash::new(encoded).map_err(|error| StoreError::Crypto(error.to_string()))?;
    match password_argon2()?.verify_password(password.as_bytes(), &parsed) {
        Ok(()) => Ok(true),
        Err(PasswordHashError::Password) => Ok(false),
        Err(error) => Err(StoreError::Crypto(error.to_string())),
    }
}

fn password_argon2() -> Result<Argon2<'static>> {
    let params =
        Params::new(19_456, 2, 1, None).map_err(|error| StoreError::Crypto(error.to_string()))?;
    Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
}

/// Validates a new password before hashing.
pub fn validate_password(password: &str) -> Result<()> {
    if password.chars().count() < MIN_PASSWORD_LEN {
        return Err(StoreError::Conflict(format!(
            "password must be at least {MIN_PASSWORD_LEN} characters"
        )));
    }
    if password.chars().count() > MAX_PASSWORD_LEN {
        return Err(StoreError::Conflict(format!(
            "password must be at most {MAX_PASSWORD_LEN} characters"
        )));
    }
    if password.trim().is_empty() {
        return Err(StoreError::Conflict(
            "password must not be blank".to_owned(),
        ));
    }
    Ok(())
}

fn session_token() -> String {
    format!(
        "{SESSION_TOKEN_PREFIX}{:032x}{:032x}",
        Uuid::new_v4().as_u128(),
        Uuid::new_v4().as_u128()
    )
}

fn token_hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

/// Ensures the tenant and root space exist for a local-auth deployment.
pub async fn ensure_local_scope(
    store: &crate::Store,
    tenant_id: TenantId,
    space_id: SpaceId,
    workspace_name: &str,
) -> Result<()> {
    let name = workspace_name.trim();
    let name = if name.is_empty() { "Lanting" } else { name };
    let mut tx = store.begin_tenant(tenant_id).await?;
    ensure_tenant(&mut tx, name).await?;
    ensure_root_space(&mut tx, space_id, name).await?;
    tx.commit().await?;
    Ok(())
}

/// Ensures the preconfigured administrator account exists.
///
/// An existing local credential is never overwritten: restarting the server
/// does not reset a password the administrator already changed.
pub async fn ensure_local_admin(
    store: &crate::Store,
    tenant_id: TenantId,
    space_id: SpaceId,
    email: &str,
    password: Option<&str>,
    display_name: &str,
    workspace_name: &str,
) -> Result<AdminBootstrap> {
    let email = email.trim().to_ascii_lowercase();
    if email.is_empty() || !email.contains('@') {
        return Err(StoreError::Conflict(
            "LANTING_ADMIN_EMAIL must be an email address".to_owned(),
        ));
    }
    let workspace_name = workspace_name.trim();
    let workspace_name = if workspace_name.is_empty() {
        "Lanting"
    } else {
        workspace_name
    };
    let mut tx = store.begin_tenant(tenant_id).await?;
    ensure_tenant(&mut tx, workspace_name).await?;
    ensure_root_space(&mut tx, space_id, workspace_name).await?;
    let display_name = if display_name.trim().is_empty() {
        "Administrator"
    } else {
        display_name.trim()
    };
    let user = users::upsert_by_email(&mut tx, &email, display_name).await?;
    memberships::upsert(&mut tx, space_id, user.id, Role::Owner).await?;

    let existing: Option<Uuid> =
        sqlx::query_scalar("SELECT user_id FROM local_credentials WHERE user_id = $1")
            .bind(user.id.into_inner())
            .fetch_optional(tx.conn())
            .await?;
    let bootstrap = if existing.is_some() {
        let must_change: bool = sqlx::query_scalar(
            "SELECT must_change_password FROM local_credentials WHERE user_id = $1",
        )
        .bind(user.id.into_inner())
        .fetch_one(tx.conn())
        .await?;
        AdminBootstrap {
            created: false,
            must_change_password: must_change,
        }
    } else {
        let Some(password) = password.filter(|value| !value.is_empty()) else {
            return Err(StoreError::Conflict(
                "LANTING_ADMIN_PASSWORD is required for the first local-auth startup".to_owned(),
            ));
        };
        validate_password(password)?;
        let hash = hash_password(password)?;
        sqlx::query(
            "INSERT INTO local_credentials
                 (user_id, tenant_id, password_hash, must_change_password, setup_completed)
             VALUES ($1, $2, $3, true, false)",
        )
        .bind(user.id.into_inner())
        .bind(tenant_id.into_inner())
        .bind(hash)
        .execute(tx.conn())
        .await?;
        AdminBootstrap {
            created: true,
            must_change_password: true,
        }
    };
    tx.commit().await?;
    Ok(bootstrap)
}

async fn ensure_tenant(tx: &mut TenantTx<'_>, name: &str) -> Result<()> {
    let tenant_id = tx.tenant_id();
    let slug = format!("lanting-{tenant_id}");
    let inserted = sqlx::query(
        "INSERT INTO tenants (id, slug, name)
         VALUES ($1, $2, $3)
         ON CONFLICT (id) DO NOTHING",
    )
    .bind(tenant_id.into_inner())
    .bind(slug)
    .bind(name)
    .execute(tx.conn())
    .await?
    .rows_affected();
    if inserted == 0 {
        let visible: Option<Uuid> = sqlx::query_scalar("SELECT id FROM tenants WHERE id = $1")
            .bind(tenant_id.into_inner())
            .fetch_optional(tx.conn())
            .await?;
        if visible.is_none() {
            return Err(StoreError::Conflict(format!(
                "tenant {tenant_id} could not be provisioned"
            )));
        }
    }
    Ok(())
}

async fn ensure_root_space(tx: &mut TenantTx<'_>, space_id: SpaceId, name: &str) -> Result<()> {
    let tenant_id = tx.tenant_id();
    let inserted = sqlx::query(
        "INSERT INTO spaces (id, tenant_id, name, description, parent_space_id, inherit_from_parent)
         VALUES ($1, $2, $3, '', NULL, false)
         ON CONFLICT (id) DO NOTHING",
    )
    .bind(space_id.into_inner())
    .bind(tenant_id.into_inner())
    .bind(name)
    .execute(tx.conn())
    .await?
    .rows_affected();
    if inserted == 0 {
        let visible: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM spaces WHERE tenant_id = $1 AND id = $2")
                .bind(tenant_id.into_inner())
                .bind(space_id.into_inner())
                .fetch_optional(tx.conn())
                .await?;
        if visible.is_none() {
            return Err(StoreError::Conflict(format!(
                "space {space_id} already exists outside tenant {tenant_id}"
            )));
        }
    }
    Ok(())
}

/// Verifies email/password and creates an opaque login session.
pub async fn login(
    store: &crate::Store,
    email: &str,
    password: &str,
) -> Result<Option<LocalLogin>> {
    use sqlx::Row;
    let email = email.trim().to_ascii_lowercase();
    let row = sqlx::query(
        "SELECT u.id, u.email, u.display_name, c.tenant_id, c.password_hash,
                c.must_change_password, c.setup_completed
           FROM users AS u
           JOIN local_credentials AS c ON c.user_id = u.id
          WHERE u.email = $1",
    )
    .bind(&email)
    .fetch_optional(&store.pool)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let password_hash: String = row.try_get("password_hash")?;
    if !verify_password(password, &password_hash)? {
        return Ok(None);
    }
    let user_id = UserId::new(row.try_get("id")?);
    let tenant_id = TenantId::new(row.try_get("tenant_id")?);
    let token = session_token();
    let expires_at = Utc::now() + Duration::days(SESSION_TTL_DAYS);
    sqlx::query(
        "INSERT INTO auth_sessions (id, tenant_id, user_id, token_hash, expires_at)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id.into_inner())
    .bind(user_id.into_inner())
    .bind(token_hash(&token))
    .bind(expires_at)
    .execute(&store.pool)
    .await?;
    Ok(Some(LocalLogin {
        token,
        expires_at,
        user_id,
        tenant_id,
        email: row.try_get("email")?,
        display_name: row.try_get("display_name")?,
        must_change_password: row.try_get("must_change_password")?,
        setup_completed: row.try_get("setup_completed")?,
    }))
}

/// Looks up an active session by its token hash.
pub async fn lookup_session(
    store: &crate::Store,
    token: &str,
) -> Result<Option<(AuthSessionRow, LocalAuthStatus)>> {
    let hash = token_hash(token);
    let row = sqlx::query_as::<_, AuthSessionRow>(
        "SELECT id, tenant_id, user_id, token_hash, expires_at, revoked_at, created_at
           FROM auth_sessions
          WHERE token_hash = $1 AND revoked_at IS NULL AND expires_at > now()",
    )
    .bind(hash)
    .fetch_optional(&store.pool)
    .await?;
    let Some(session) = row else {
        return Ok(None);
    };
    let status = sqlx::query_as::<_, LocalCredentialRow>(
        "SELECT user_id, tenant_id, password_hash, must_change_password,
                setup_completed, updated_at
           FROM local_credentials
          WHERE user_id = $1",
    )
    .bind(session.user_id.into_inner())
    .fetch_optional(&store.pool)
    .await?
    .map(|credential| LocalAuthStatus {
        must_change_password: credential.must_change_password,
        setup_completed: credential.setup_completed,
    })
    .unwrap_or_else(LocalAuthStatus::external);
    Ok(Some((session, status)))
}

/// Loads local onboarding status for a user.
pub async fn get_status(tx: &mut TenantTx<'_>, user_id: UserId) -> Result<LocalAuthStatus> {
    use sqlx::Row;
    let status = sqlx::query(
        "SELECT must_change_password, setup_completed
           FROM local_credentials
          WHERE user_id = $1",
    )
    .bind(user_id.into_inner())
    .fetch_optional(tx.conn())
    .await?
    .map(|row| -> Result<LocalAuthStatus> {
        Ok(LocalAuthStatus {
            must_change_password: row.try_get("must_change_password")?,
            setup_completed: row.try_get("setup_completed")?,
        })
    })
    .transpose()?;
    Ok(status.unwrap_or_else(LocalAuthStatus::external))
}

/// Returns the root (or first) space of a local user for the setup wizard.
pub async fn primary_space(
    store: &crate::Store,
    tenant_id: TenantId,
    user_id: UserId,
) -> Result<Option<SpaceId>> {
    let mut tx = store.begin_tenant(tenant_id).await?;
    let rows = memberships::list_for_user(&mut tx, user_id).await?;
    Ok(rows
        .iter()
        .find(|row| row.space_parent_space_id.is_none())
        .or_else(|| rows.first())
        .map(|row| row.space_id))
}

/// Changes a local password after verifying the current one.
pub async fn change_password(
    store: &crate::Store,
    user_id: UserId,
    current_password: &str,
    new_password: &str,
) -> Result<()> {
    use sqlx::Row;
    let row =
        sqlx::query("SELECT tenant_id, password_hash FROM local_credentials WHERE user_id = $1")
            .bind(user_id.into_inner())
            .fetch_optional(&store.pool)
            .await?
            .ok_or_else(|| StoreError::Conflict("local password is not configured".to_owned()))?;
    let tenant_id = TenantId::new(row.try_get("tenant_id")?);
    let current_hash: String = row.try_get("password_hash")?;
    if !verify_password(current_password, &current_hash)? {
        return Err(StoreError::Conflict(
            "current password is incorrect".to_owned(),
        ));
    }
    if current_password == new_password {
        return Err(StoreError::Conflict(
            "new password must differ from the current password".to_owned(),
        ));
    }
    validate_password(new_password)?;
    let hash = hash_password(new_password)?;
    let mut tx = store.begin_tenant(tenant_id).await?;
    sqlx::query(
        "UPDATE local_credentials
            SET password_hash = $2, must_change_password = false, updated_at = now()
          WHERE user_id = $1",
    )
    .bind(user_id.into_inner())
    .bind(hash)
    .execute(tx.conn())
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Completes the first-login workspace initialization wizard.
#[allow(clippy::too_many_arguments)]
pub async fn complete_setup(
    store: &crate::Store,
    tenant_id: TenantId,
    space_id: SpaceId,
    user_id: UserId,
    workspace_name: &str,
    description: &str,
    default_model: Option<&str>,
    allowed_models: Option<&[String]>,
    workspace_instructions: Option<&str>,
) -> Result<()> {
    let name = workspace_name.trim();
    if name.is_empty() || name.chars().count() > 120 {
        return Err(StoreError::Conflict(
            "workspace name must be 1..=120 characters".to_owned(),
        ));
    }
    let description = description.trim();
    if description.chars().count() > 2000 {
        return Err(StoreError::Conflict(
            "workspace description must be at most 2000 characters".to_owned(),
        ));
    }
    let mut tx = store.begin_tenant(tenant_id).await?;
    let row = spaces::get(&mut tx, space_id).await?;
    spaces::update_details(
        &mut tx,
        space_id,
        name,
        Some(description),
        Some(row.parent_space_id),
        Some(row.inherit_from_parent),
    )
    .await?;
    if let Some(models) = allowed_models {
        integrations::update_allowed_models(&mut tx, space_id, models).await?;
    }
    if default_model.is_some() || workspace_instructions.is_some() {
        integrations::update_workspace_defaults(
            &mut tx,
            space_id,
            Some(default_model.map(str::to_owned)),
            workspace_instructions,
        )
        .await?;
    }
    sqlx::query(
        "UPDATE local_credentials
            SET setup_completed = true, updated_at = now()
          WHERE user_id = $1 AND tenant_id = $2",
    )
    .bind(user_id.into_inner())
    .bind(tenant_id.into_inner())
    .execute(tx.conn())
    .await?;
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_hash_roundtrips_and_rejects_wrong_password() {
        let hash = hash_password("correct-horse-battery").unwrap();
        assert!(verify_password("correct-horse-battery", &hash).unwrap());
        assert!(!verify_password("wrong-password", &hash).unwrap());
    }

    #[test]
    fn password_policy_enforces_minimum_length() {
        assert!(validate_password("short").is_err());
        assert!(validate_password("long-enough-password").is_ok());
    }
}
