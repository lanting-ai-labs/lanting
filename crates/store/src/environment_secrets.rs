//! Per-user encrypted secrets for cloud-computer environments.
//!
//! Metadata queries never select ciphertext. Only [`find_values`] reads the
//! sealed values, and callers must decrypt them with [`crate::crypto::Cipher`]
//! without logging or returning plaintext.

use lanting_types::{SpaceId, UserId};
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::{EnvironmentSecretRow, EnvironmentSecretValue};
use crate::tx::TenantTx;

const REDACTED_COLUMNS: &str = "id, tenant_id, space_id, user_id, name, created_at, updated_at";

/// Fields required to create or replace one personal secret.
#[derive(Clone, Debug)]
pub struct NewEnvironmentSecret<'a> {
    pub space_id: SpaceId,
    pub user_id: UserId,
    pub name: &'a str,
    pub ciphertext: &'a [u8],
    pub nonce: &'a [u8],
}

/// Lists one user's secret metadata in a space.
pub async fn list(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
) -> Result<Vec<EnvironmentSecretRow>> {
    let rows = sqlx::query_as::<_, EnvironmentSecretRow>(&format!(
        "SELECT {REDACTED_COLUMNS}
           FROM environment_secrets
          WHERE tenant_id = $1 AND space_id = $2 AND user_id = $3
          ORDER BY name"
    ))
    .bind(tx.tenant_id().into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Creates or replaces one personal secret and returns redacted metadata.
pub async fn upsert(
    tx: &mut TenantTx<'_>,
    new: NewEnvironmentSecret<'_>,
) -> Result<EnvironmentSecretRow> {
    let row = sqlx::query_as::<_, EnvironmentSecretRow>(&format!(
        "INSERT INTO environment_secrets
             (id, tenant_id, space_id, user_id, name, ciphertext, nonce)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         ON CONFLICT (tenant_id, space_id, user_id, name)
         DO UPDATE SET ciphertext = EXCLUDED.ciphertext,
                       nonce = EXCLUDED.nonce,
                       updated_at = now()
         RETURNING {REDACTED_COLUMNS}"
    ))
    .bind(Uuid::new_v4())
    .bind(tx.tenant_id().into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.user_id.into_inner())
    .bind(new.name)
    .bind(new.ciphertext)
    .bind(new.nonce)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Loads sealed values for the requested names.
pub async fn find_values(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
    names: &[String],
) -> Result<Vec<EnvironmentSecretValue>> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let rows = sqlx::query_as::<_, EnvironmentSecretValue>(
        "SELECT name, ciphertext, nonce
           FROM environment_secrets
          WHERE tenant_id = $1
            AND space_id = $2
            AND user_id = $3
            AND name = ANY($4)
          ORDER BY name",
    )
    .bind(tx.tenant_id().into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .bind(names)
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Deletes one personal secret.
pub async fn delete(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
    name: &str,
) -> Result<EnvironmentSecretRow> {
    let row = sqlx::query_as::<_, EnvironmentSecretRow>(&format!(
        "DELETE FROM environment_secrets
          WHERE tenant_id = $1 AND space_id = $2 AND user_id = $3 AND name = $4
         RETURNING {REDACTED_COLUMNS}"
    ))
    .bind(tx.tenant_id().into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .bind(name)
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("environment_secret", name))
}
