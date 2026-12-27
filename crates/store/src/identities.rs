//! Persistence for external OIDC subject bindings.

use lanting_types::UserId;

use crate::error::Result;
use crate::models::{OidcIdentityRow, UserRow};
use crate::tx::TenantTx;

/// Resolves an OIDC subject to its local user.
pub async fn find_user(
    tx: &mut TenantTx<'_>,
    issuer: &str,
    subject: &str,
) -> Result<Option<UserRow>> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, UserRow>(
        "SELECT u.id, u.email, u.display_name, u.preferences, u.created_at
           FROM oidc_identities AS i
           JOIN users AS u ON u.id = i.user_id
          WHERE i.tenant_id = $1
            AND i.issuer = $2
            AND i.subject = $3",
    )
    .bind(tenant_id.into_inner())
    .bind(issuer)
    .bind(subject)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row)
}

/// Loads the external identity binding for one local user.
pub async fn get(
    tx: &mut TenantTx<'_>,
    issuer: &str,
    subject: &str,
) -> Result<Option<OidcIdentityRow>> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, OidcIdentityRow>(
        "SELECT tenant_id, user_id, issuer, subject, email, created_at, updated_at
           FROM oidc_identities
          WHERE tenant_id = $1 AND issuer = $2 AND subject = $3",
    )
    .bind(tenant_id.into_inner())
    .bind(issuer)
    .bind(subject)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row)
}

/// Binds an OIDC subject to a user, refreshing the recorded email.
pub async fn upsert(
    tx: &mut TenantTx<'_>,
    user_id: UserId,
    issuer: &str,
    subject: &str,
    email: Option<&str>,
) -> Result<OidcIdentityRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, OidcIdentityRow>(
        "INSERT INTO oidc_identities (tenant_id, user_id, issuer, subject, email)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (tenant_id, issuer, subject) DO UPDATE
            SET user_id = EXCLUDED.user_id,
                email = COALESCE(EXCLUDED.email, oidc_identities.email),
                updated_at = now()
         RETURNING tenant_id, user_id, issuer, subject, email, created_at, updated_at",
    )
    .bind(tenant_id.into_inner())
    .bind(user_id.into_inner())
    .bind(issuer)
    .bind(subject)
    .bind(email.map(|value| value.trim().to_ascii_lowercase()))
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}
