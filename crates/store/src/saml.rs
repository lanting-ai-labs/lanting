//! Global state for SAML assertion replay protection and one-time login codes.

use chrono::{DateTime, Utc};
use lanting_types::{TenantId, UserId};

use crate::Store;
use crate::error::Result;
use crate::models::{SamlAuthCodeRow, SamlAuthRequestRow};
use crate::tx::TenantTx;

/// Fields required to create a one-time SAML login code.
#[derive(Clone, Debug)]
pub struct NewSamlAuthCode<'a> {
    /// SHA-256 hex digest of the one-time code.
    pub code_hash: &'a str,
    /// Tenant selected by the deployment's SAML configuration.
    pub tenant_id: TenantId,
    /// Provisioned local user.
    pub user_id: UserId,
    /// Bound identity issuer, derived from the IdP entity id.
    pub issuer: &'a str,
    /// SAML NameID subject.
    pub subject: &'a str,
    /// Verified email address.
    pub email: &'a str,
    /// Display name.
    pub display_name: &'a str,
    /// Client callback URL.
    pub redirect_uri: &'a str,
    /// Opaque client-side state value.
    pub client_state: &'a str,
    /// Code expiration.
    pub expires_at: DateTime<Utc>,
}

/// Fields required to persist a pending SAML login request.
#[derive(Clone, Debug)]
pub struct NewSamlAuthRequest<'a> {
    /// Opaque RelayState value.
    pub relay_state: &'a str,
    /// SAML AuthnRequest id.
    pub request_id: &'a str,
    /// Client callback URL.
    pub redirect_uri: &'a str,
    /// Opaque client-side state.
    pub client_state: &'a str,
    /// Request expiration.
    pub expires_at: DateTime<Utc>,
}

/// Persists a pending SAML login request.
pub async fn create_auth_request(
    tx: &mut TenantTx<'_>,
    new: NewSamlAuthRequest<'_>,
) -> Result<SamlAuthRequestRow> {
    let row = sqlx::query_as::<_, SamlAuthRequestRow>(
        "INSERT INTO saml_auth_requests
             (relay_state, request_id, redirect_uri, client_state, expires_at)
         VALUES ($1, $2, $3, $4, $5)
         RETURNING *",
    )
    .bind(new.relay_state)
    .bind(new.request_id)
    .bind(new.redirect_uri)
    .bind(new.client_state)
    .bind(new.expires_at)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Records an accepted SAML assertion until its replay window ends.
///
/// Returns `false` when the assertion id has already been seen.
pub async fn record_assertion(
    tx: &mut TenantTx<'_>,
    assertion_id: &str,
    expires_at: DateTime<Utc>,
) -> Result<bool> {
    let row = sqlx::query_scalar::<_, String>(
        "INSERT INTO saml_assertions (assertion_id, expires_at)
         VALUES ($1, $2)
         ON CONFLICT (assertion_id) DO NOTHING
         RETURNING assertion_id",
    )
    .bind(assertion_id)
    .bind(expires_at)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row.is_some())
}

/// Creates a one-time authorization code.
pub async fn create_auth_code(
    tx: &mut TenantTx<'_>,
    new: NewSamlAuthCode<'_>,
) -> Result<SamlAuthCodeRow> {
    let row = sqlx::query_as::<_, SamlAuthCodeRow>(
        "INSERT INTO saml_auth_codes
             (code_hash, tenant_id, user_id, issuer, subject, email,
              display_name, redirect_uri, client_state, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
         RETURNING *",
    )
    .bind(new.code_hash)
    .bind(new.tenant_id.into_inner())
    .bind(new.user_id.into_inner())
    .bind(new.issuer)
    .bind(new.subject)
    .bind(new.email)
    .bind(new.display_name)
    .bind(new.redirect_uri)
    .bind(new.client_state)
    .bind(new.expires_at)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

impl Store {
    /// Atomically consumes an unexpired pending SAML login request.
    pub async fn consume_saml_auth_request(
        &self,
        relay_state: &str,
    ) -> Result<Option<SamlAuthRequestRow>> {
        let row = sqlx::query_as::<_, SamlAuthRequestRow>(
            "DELETE FROM saml_auth_requests
              WHERE relay_state = $1
                AND expires_at > now()
             RETURNING *",
        )
        .bind(relay_state)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row)
    }

    /// Atomically consumes an unexpired one-time SAML login code.
    pub async fn consume_saml_auth_code(&self, code_hash: &str) -> Result<Option<SamlAuthCodeRow>> {
        let row = sqlx::query_as::<_, SamlAuthCodeRow>(
            "UPDATE saml_auth_codes
                SET consumed_at = now()
              WHERE code_hash = $1
                AND consumed_at IS NULL
                AND expires_at > now()
             RETURNING *",
        )
        .bind(code_hash)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row)
    }

    /// Removes expired assertion replay entries and consumed/expired login codes.
    pub async fn purge_expired_saml_state(&self) -> Result<u64> {
        let assertions = sqlx::query("DELETE FROM saml_assertions WHERE expires_at <= now()")
            .execute(&self.pool)
            .await?
            .rows_affected();
        let codes = sqlx::query(
            "DELETE FROM saml_auth_codes
              WHERE expires_at <= now() OR consumed_at IS NOT NULL",
        )
        .execute(&self.pool)
        .await?
        .rows_affected();
        let requests = sqlx::query("DELETE FROM saml_auth_requests WHERE expires_at <= now()")
            .execute(&self.pool)
            .await?
            .rows_affected();
        Ok(assertions + codes + requests)
    }
}
