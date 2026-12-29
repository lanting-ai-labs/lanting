//! Account PINs and short-lived unlock grants for locked conversations.

use argon2::password_hash::{
    Error as PasswordHashError, PasswordHash, PasswordHasher, PasswordVerifier, SaltString,
};
use argon2::{Algorithm, Argon2, Params, Version};
use chrono::{DateTime, Duration, Utc};
use lanting_types::{TenantId, UserId};
use rand::RngCore;
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::LockedChatPinRow;
use crate::tx::TenantTx;

/// Failed PIN attempts allowed before a temporary lockout.
pub const MAX_FAILED_PIN_ATTEMPTS: i32 = 5;
/// Duration of a failed-attempt lockout.
pub const PIN_LOCKOUT_MINUTES: i64 = 5;

/// Current PIN configuration state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockedChatPinStatus {
    /// Whether a PIN has been configured.
    pub configured: bool,
    /// Temporary lockout deadline after repeated failures.
    pub locked_until: Option<DateTime<Utc>>,
    /// Attempts remaining before the next lockout.
    pub attempts_remaining: i32,
}

/// Result of verifying a locked-chat PIN.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VerifyPinResult {
    /// PIN matches and failure state was reset.
    Valid,
    /// PIN does not match.
    Invalid,
    /// Repeated failures temporarily blocked verification.
    Locked(DateTime<Utc>),
    /// No PIN has been configured for this user.
    NotConfigured,
}

/// Hashes a 4-digit PIN with Argon2id and a fresh random salt.
pub fn hash_pin(pin: &str) -> Result<String> {
    let mut salt_bytes = [0u8; 16];
    rand::rng().fill_bytes(&mut salt_bytes);
    let salt = SaltString::encode_b64(&salt_bytes)
        .map_err(|error| StoreError::Crypto(error.to_string()))?;
    pin_argon2()?
        .hash_password(pin.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|error| StoreError::Crypto(error.to_string()))
}

/// Verifies one PIN against a stored Argon2 PHC hash.
pub fn verify_pin_hash(pin: &str, encoded: &str) -> Result<bool> {
    let parsed =
        PasswordHash::new(encoded).map_err(|error| StoreError::Crypto(error.to_string()))?;
    match pin_argon2()?.verify_password(pin.as_bytes(), &parsed) {
        Ok(()) => Ok(true),
        Err(PasswordHashError::Password) => Ok(false),
        Err(error) => Err(StoreError::Crypto(error.to_string())),
    }
}

fn pin_argon2() -> Result<Argon2<'static>> {
    let params =
        Params::new(19_456, 2, 1, None).map_err(|error| StoreError::Crypto(error.to_string()))?;
    Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
}

async fn get_pin(tx: &mut TenantTx<'_>, user_id: UserId) -> Result<Option<LockedChatPinRow>> {
    sqlx::query_as::<_, LockedChatPinRow>(
        "SELECT user_id, pin_hash, failed_attempts, locked_until, created_at, updated_at
           FROM locked_chat_pins
          WHERE user_id = $1",
    )
    .bind(user_id.into_inner())
    .fetch_optional(tx.conn())
    .await
    .map_err(Into::into)
}

/// Loads the caller's PIN state without exposing the hash.
pub async fn status(tx: &mut TenantTx<'_>, user_id: UserId) -> Result<LockedChatPinStatus> {
    let Some(row) = get_pin(tx, user_id).await? else {
        return Ok(LockedChatPinStatus {
            configured: false,
            locked_until: None,
            attempts_remaining: MAX_FAILED_PIN_ATTEMPTS,
        });
    };
    let now = Utc::now();
    let locked_until = row.locked_until.filter(|until| *until > now);
    Ok(LockedChatPinStatus {
        configured: true,
        locked_until,
        attempts_remaining: if locked_until.is_some() {
            0
        } else {
            (MAX_FAILED_PIN_ATTEMPTS - row.failed_attempts).max(0)
        },
    })
}

/// Returns whether the user has configured a locked-chat PIN.
pub async fn configured(tx: &mut TenantTx<'_>, user_id: UserId) -> Result<bool> {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM locked_chat_pins WHERE user_id = $1)",
    )
    .bind(user_id.into_inner())
    .fetch_one(tx.conn())
    .await
    .map_err(Into::into)
}

/// Verifies a PIN while enforcing and updating the persistent throttle state.
pub async fn verify(tx: &mut TenantTx<'_>, user_id: UserId, pin: &str) -> Result<VerifyPinResult> {
    let Some(row) = get_pin(tx, user_id).await? else {
        return Ok(VerifyPinResult::NotConfigured);
    };
    let now = Utc::now();
    if let Some(until) = row.locked_until.filter(|until| *until > now) {
        return Ok(VerifyPinResult::Locked(until));
    }
    if verify_pin_hash(pin, &row.pin_hash)? {
        sqlx::query(
            "UPDATE locked_chat_pins
                SET failed_attempts = 0,
                    locked_until = NULL,
                    updated_at = now()
              WHERE user_id = $1",
        )
        .bind(user_id.into_inner())
        .execute(tx.conn())
        .await?;
        return Ok(VerifyPinResult::Valid);
    }
    let attempts = row.failed_attempts.saturating_add(1);
    if attempts >= MAX_FAILED_PIN_ATTEMPTS {
        let until = now + Duration::minutes(PIN_LOCKOUT_MINUTES);
        sqlx::query(
            "UPDATE locked_chat_pins
                SET failed_attempts = 0,
                    locked_until = $2,
                    updated_at = now()
              WHERE user_id = $1",
        )
        .bind(user_id.into_inner())
        .bind(until)
        .execute(tx.conn())
        .await?;
        Ok(VerifyPinResult::Locked(until))
    } else {
        sqlx::query(
            "UPDATE locked_chat_pins
                SET failed_attempts = $2,
                    locked_until = NULL,
                    updated_at = now()
              WHERE user_id = $1",
        )
        .bind(user_id.into_inner())
        .bind(attempts)
        .execute(tx.conn())
        .await?;
        Ok(VerifyPinResult::Invalid)
    }
}

/// Creates or replaces a PIN hash and revokes every prior unlock grant.
pub async fn set_pin(tx: &mut TenantTx<'_>, user_id: UserId, pin_hash: &str) -> Result<()> {
    sqlx::query(
        "INSERT INTO locked_chat_pins (user_id, pin_hash)
         VALUES ($1, $2)
         ON CONFLICT (user_id) DO UPDATE
            SET pin_hash = EXCLUDED.pin_hash,
                failed_attempts = 0,
                locked_until = NULL,
                updated_at = now()",
    )
    .bind(user_id.into_inner())
    .bind(pin_hash)
    .execute(tx.conn())
    .await?;
    revoke_all_unlocks(tx, user_id).await
}

/// Revokes every active unlock grant of one user.
pub async fn revoke_all_unlocks(tx: &mut TenantTx<'_>, user_id: UserId) -> Result<()> {
    sqlx::query(
        "UPDATE locked_chat_unlocks
            SET revoked_at = COALESCE(revoked_at, now())
          WHERE user_id = $1 AND revoked_at IS NULL",
    )
    .bind(user_id.into_inner())
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Stores one short-lived unlock grant, revoking older active grants first.
pub async fn create_unlock(
    tx: &mut TenantTx<'_>,
    tenant_id: TenantId,
    user_id: UserId,
    token_hash: &str,
    expires_at: DateTime<Utc>,
) -> Result<()> {
    sqlx::query(
        "UPDATE locked_chat_unlocks
            SET revoked_at = COALESCE(revoked_at, now())
          WHERE tenant_id = $1 AND user_id = $2 AND revoked_at IS NULL",
    )
    .bind(tenant_id.into_inner())
    .bind(user_id.into_inner())
    .execute(tx.conn())
    .await?;
    sqlx::query(
        "INSERT INTO locked_chat_unlocks
             (id, tenant_id, user_id, token_hash, expires_at)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id.into_inner())
    .bind(user_id.into_inner())
    .bind(token_hash)
    .bind(expires_at)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Returns whether a presented unlock hash is active for the user.
pub async fn unlock_is_valid(
    tx: &mut TenantTx<'_>,
    tenant_id: TenantId,
    user_id: UserId,
    token_hash: &str,
) -> Result<bool> {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (
             SELECT 1
               FROM locked_chat_unlocks
              WHERE tenant_id = $1
                AND user_id = $2
                AND token_hash = $3
                AND revoked_at IS NULL
                AND expires_at > now()
         )",
    )
    .bind(tenant_id.into_inner())
    .bind(user_id.into_inner())
    .bind(token_hash)
    .fetch_one(tx.conn())
    .await
    .map_err(Into::into)
}

/// Removes a PIN and unlocks every session owned by the verified user.
pub async fn remove_pin_and_unlock_sessions(tx: &mut TenantTx<'_>, user_id: UserId) -> Result<()> {
    // The caller has already verified the current PIN. Temporarily enable the
    // system bypass so locked rows owned by this user can be restored.
    sqlx::query("SELECT set_config('app.project_acl_bypass', 'on', true)")
        .execute(tx.conn())
        .await?;
    sqlx::query(
        "UPDATE sessions
            SET locked = false,
                locked_at = NULL,
                updated_at = now()
          WHERE created_by_user_id = $1 AND locked",
    )
    .bind(user_id.into_inner())
    .execute(tx.conn())
    .await?;
    sqlx::query("DELETE FROM locked_chat_pins WHERE user_id = $1")
        .bind(user_id.into_inner())
        .execute(tx.conn())
        .await?;
    revoke_all_unlocks(tx, user_id).await
}
