//! Per-user GitHub account connections with sealed access tokens.

use lanting_types::{SpaceId, UserId};

use crate::error::{Result, StoreError};
use crate::models::GitHubConnectionRow;
use crate::tx::TenantTx;

/// Fields required to create or replace one GitHub connection.
#[derive(Clone, Debug)]
pub struct NewGitHubConnection<'a> {
    /// Space where the connection is available.
    pub space_id: SpaceId,
    /// User who owns the token.
    pub user_id: UserId,
    /// GitHub login returned by `GET /user`.
    pub login: &'a str,
    /// Optional display name returned by GitHub.
    pub display_name: &'a str,
    /// Optional avatar URL returned by GitHub.
    pub avatar_url: &'a str,
    /// Normalized GitHub REST API base URL.
    pub base_url: &'a str,
    /// AEAD ciphertext of the access token.
    pub ciphertext: &'a [u8],
    /// Nonce used to seal the token.
    pub nonce: &'a [u8],
}

/// Secret material loaded only by the worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubConnectionSecret {
    /// GitHub login for diagnostics.
    pub login: String,
    /// Normalized GitHub REST API base URL.
    pub base_url: String,
    /// AEAD ciphertext of the access token.
    pub ciphertext: Vec<u8>,
    /// Nonce used to seal the token.
    pub nonce: Vec<u8>,
}

/// Loads one user's redacted GitHub connection.
pub async fn get(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
) -> Result<Option<GitHubConnectionRow>> {
    let tenant_id = tx.tenant_id();
    sqlx::query_as::<_, GitHubConnectionRow>(
        "SELECT tenant_id, space_id, user_id, login, display_name, avatar_url, base_url,
                created_at, updated_at
           FROM github_connections
          WHERE tenant_id = $1 AND space_id = $2 AND user_id = $3",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .fetch_optional(tx.conn())
    .await
    .map_err(Into::into)
}

/// Loads the sealed token material for one user's GitHub connection.
pub async fn get_secret(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
) -> Result<Option<GitHubConnectionSecret>> {
    let tenant_id = tx.tenant_id();
    let row: Option<(String, String, Vec<u8>, Vec<u8>)> = sqlx::query_as(
        "SELECT login, base_url, token_ciphertext, token_nonce
           FROM github_connections
          WHERE tenant_id = $1 AND space_id = $2 AND user_id = $3",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .fetch_optional(tx.conn())
    .await?;
    Ok(row.map(
        |(login, base_url, ciphertext, nonce)| GitHubConnectionSecret {
            login,
            base_url,
            ciphertext,
            nonce,
        },
    ))
}

/// Creates or replaces one user's GitHub connection.
pub async fn upsert(
    tx: &mut TenantTx<'_>,
    new: NewGitHubConnection<'_>,
) -> Result<GitHubConnectionRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, GitHubConnectionRow>(
        "INSERT INTO github_connections
             (tenant_id, space_id, user_id, login, display_name, avatar_url,
              base_url, token_ciphertext, token_nonce)
         SELECT $1, s.id, $3, $4, $5, $6, $7, $8, $9
           FROM spaces AS s
          WHERE s.tenant_id = $1 AND s.id = $2
         ON CONFLICT (tenant_id, space_id, user_id) DO UPDATE
            SET login = EXCLUDED.login,
                display_name = EXCLUDED.display_name,
                avatar_url = EXCLUDED.avatar_url,
                base_url = EXCLUDED.base_url,
                token_ciphertext = EXCLUDED.token_ciphertext,
                token_nonce = EXCLUDED.token_nonce,
                updated_at = now()
         RETURNING tenant_id, space_id, user_id, login, display_name, avatar_url, base_url,
                   created_at, updated_at",
    )
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.user_id.into_inner())
    .bind(new.login)
    .bind(new.display_name)
    .bind(new.avatar_url)
    .bind(new.base_url)
    .bind(new.ciphertext)
    .bind(new.nonce)
    .fetch_optional(tx.conn())
    .await?
    .ok_or_else(|| StoreError::not_found("space", new.space_id))?;
    Ok(row)
}

/// Removes one user's GitHub connection and returns whether a row existed.
pub async fn delete(tx: &mut TenantTx<'_>, space_id: SpaceId, user_id: UserId) -> Result<bool> {
    let tenant_id = tx.tenant_id();
    let changed = sqlx::query(
        "DELETE FROM github_connections
          WHERE tenant_id = $1 AND space_id = $2 AND user_id = $3",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .execute(tx.conn())
    .await?
    .rows_affected();
    Ok(changed > 0)
}
