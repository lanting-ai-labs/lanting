//! Repository for `provider_credentials`.
//!
//! The table stores BYOK API keys as AEAD ciphertext only (see
//! [`crate::crypto`]). Every function except [`get_ciphertext`] works on
//! [`CredentialRow`], which does not even carry the ciphertext columns: the
//! metadata path cannot leak the secret by accident.

use lanting_types::SpaceId;
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::CredentialRow;
use crate::tx::TenantTx;

/// The maximum number of credentials a single [`list_redacted`] call returns.
pub const MAX_LIST_LIMIT: i64 = 200;

/// Columns of a redacted credential row, in the order the struct declares
/// them. `ciphertext` and `nonce` are deliberately absent.
const REDACTED_COLUMNS: &str = "id, tenant_id, space_id, provider, label, created_at, revoked_at";

/// Fields required to store a sealed credential.
#[derive(Clone, Debug)]
pub struct NewCredential<'a> {
    /// Space the credential belongs to.
    pub space_id: SpaceId,
    /// Provider the key is for, e.g. `openai`.
    pub provider: &'a str,
    /// Human readable label chosen by the user.
    pub label: &'a str,
    /// AEAD ciphertext of the API key.
    pub ciphertext: &'a [u8],
    /// Nonce the ciphertext was sealed with.
    pub nonce: &'a [u8],
}

/// The secret material of one credential, as stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CredentialSecret {
    /// Provider the key is for.
    pub provider: String,
    /// AEAD ciphertext of the API key.
    pub ciphertext: Vec<u8>,
    /// Nonce the ciphertext was sealed with.
    pub nonce: Vec<u8>,
}

/// Stores a sealed credential and returns its redacted row.
pub async fn insert(tx: &mut TenantTx<'_>, new: NewCredential<'_>) -> Result<CredentialRow> {
    let id = Uuid::new_v4();
    let tenant_id = tx.tenant_id();

    let row = sqlx::query_as::<_, CredentialRow>(
        "INSERT INTO provider_credentials
             (id, tenant_id, space_id, provider, label, ciphertext, nonce)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         RETURNING id, tenant_id, space_id, provider, label, created_at, revoked_at",
    )
    .bind(id)
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.provider)
    .bind(new.label)
    .bind(new.ciphertext)
    .bind(new.nonce)
    .fetch_one(tx.conn())
    .await?;

    Ok(row)
}

/// Lists the live credentials of the tenant, newest first.
///
/// The returned rows never contain the ciphertext or the nonce. Revoked
/// credentials (`revoked_at IS NOT NULL`) are hidden.
pub async fn list_redacted(
    tx: &mut TenantTx<'_>,
    space_id: Option<SpaceId>,
    limit: i64,
) -> Result<Vec<CredentialRow>> {
    let tenant_id = tx.tenant_id();
    let limit = limit.clamp(1, MAX_LIST_LIMIT);

    let rows = sqlx::query_as::<_, CredentialRow>(&format!(
        "SELECT {REDACTED_COLUMNS}
           FROM provider_credentials
          WHERE tenant_id = $1
            AND ($2::uuid IS NULL OR space_id = $2)
            AND revoked_at IS NULL
          ORDER BY created_at DESC, id
          LIMIT $3"
    ))
    .bind(tenant_id.into_inner())
    .bind(space_id.map(SpaceId::into_inner))
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;

    Ok(rows)
}

/// Loads the ciphertext and nonce of one live credential.
///
/// This is the only function that reads the secret columns; callers must
/// decrypt it with [`crate::crypto::Cipher`] and must never echo the result.
/// A revoked or unknown credential yields [`StoreError::NotFound`].
pub async fn get_ciphertext(tx: &mut TenantTx<'_>, id: Uuid) -> Result<CredentialSecret> {
    let tenant_id = tx.tenant_id();

    let row: Option<(String, Vec<u8>, Vec<u8>)> = sqlx::query_as(
        "SELECT provider, ciphertext, nonce
           FROM provider_credentials
          WHERE tenant_id = $1 AND id = $2 AND revoked_at IS NULL",
    )
    .bind(tenant_id.into_inner())
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;

    let (provider, ciphertext, nonce) =
        row.ok_or_else(|| StoreError::not_found("credential", id))?;

    Ok(CredentialSecret {
        provider,
        ciphertext,
        nonce,
    })
}

/// Loads the newest live credential for one provider in a space.
///
/// The worker uses this to resolve BYOK credentials per run without exposing
/// ciphertext through the gateway.
pub async fn find_live_by_providers(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    providers: &[String],
) -> Result<Option<CredentialSecret>> {
    let tenant_id = tx.tenant_id();
    let row: Option<(String, Vec<u8>, Vec<u8>)> = sqlx::query_as(
        "SELECT provider, ciphertext, nonce
           FROM provider_credentials
          WHERE tenant_id = $1
            AND space_id = $2
            AND provider = ANY($3)
            AND revoked_at IS NULL
          ORDER BY created_at DESC, id DESC
          LIMIT 1",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(providers)
    .fetch_optional(tx.conn())
    .await?;

    Ok(row.map(|(provider, ciphertext, nonce)| CredentialSecret {
        provider,
        ciphertext,
        nonce,
    }))
}

/// Revokes a credential by stamping `revoked_at`, keeping the row for audit.
///
/// Revoking twice is a no-op: the original `revoked_at` is kept. A credential
/// that does not exist in this tenant yields [`StoreError::NotFound`].
pub async fn revoke(tx: &mut TenantTx<'_>, id: Uuid) -> Result<CredentialRow> {
    let tenant_id = tx.tenant_id();

    let row = sqlx::query_as::<_, CredentialRow>(
        "UPDATE provider_credentials
            SET revoked_at = COALESCE(revoked_at, now())
          WHERE tenant_id = $1 AND id = $2
         RETURNING id, tenant_id, space_id, provider, label, created_at, revoked_at",
    )
    .bind(tenant_id.into_inner())
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;

    row.ok_or_else(|| StoreError::not_found("credential", id))
}
