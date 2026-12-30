//! Repository for team and personal model provider configurations.

use chrono::{DateTime, Utc};
use lanting_types::{SpaceId, TenantId, UserId};
use serde_json::Value;
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::spaces;
use crate::tx::TenantTx;

/// Maximum number of configurations returned by a list call.
pub const MAX_LIST_LIMIT: i64 = 200;

const REDACTED_COLUMNS: &str = "id, tenant_id, space_id, user_id, scope, name, provider, \
    base_url, models, created_at, updated_at, revoked_at";

/// A redacted model configuration row.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelConfigRow {
    /// Configuration identifier.
    pub id: Uuid,
    /// Owning tenant.
    pub tenant_id: TenantId,
    /// Space the configuration belongs to.
    pub space_id: SpaceId,
    /// Owner for personal configurations.
    pub user_id: Option<UserId>,
    /// `team` or `personal`.
    pub scope: String,
    /// Human readable configuration name.
    pub name: String,
    /// Provider adapter name.
    pub provider: String,
    /// Upstream API base URL.
    pub base_url: String,
    /// JSON array of model metadata entries.
    pub models: Value,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
    /// Revocation timestamp.
    pub revoked_at: Option<DateTime<Utc>>,
}

/// Secret material for resolving a model configuration.
#[derive(Clone, Debug)]
pub struct ModelConfigSecret {
    /// Redacted metadata row.
    pub row: ModelConfigRow,
    /// Encrypted API token.
    pub ciphertext: Vec<u8>,
    /// AEAD nonce for the encrypted API token.
    pub nonce: Vec<u8>,
}

/// Fields required to insert a model configuration.
#[derive(Clone, Debug)]
pub struct NewModelConfig<'a> {
    /// Space the configuration belongs to.
    pub space_id: SpaceId,
    /// Owner for personal configurations.
    pub user_id: Option<UserId>,
    /// `team` or `personal`.
    pub scope: &'a str,
    /// Human readable configuration name.
    pub name: &'a str,
    /// Provider adapter name.
    pub provider: &'a str,
    /// Upstream API base URL.
    pub base_url: &'a str,
    /// Encrypted API token.
    pub ciphertext: &'a [u8],
    /// AEAD nonce for the encrypted API token.
    pub nonce: &'a [u8],
    /// Model metadata JSON.
    pub models: &'a Value,
}

/// Mutable fields of a model configuration.
#[derive(Clone, Debug)]
pub struct ModelConfigUpdate<'a> {
    /// New configuration name.
    pub name: &'a str,
    /// New provider adapter name.
    pub provider: &'a str,
    /// New upstream API base URL.
    pub base_url: &'a str,
    /// New model metadata JSON.
    pub models: &'a Value,
    /// Optional replacement ciphertext.
    pub ciphertext: Option<&'a [u8]>,
    /// Optional replacement nonce.
    pub nonce: Option<&'a [u8]>,
}

fn row_from_pg(row: &sqlx::postgres::PgRow) -> Result<ModelConfigRow> {
    use sqlx::Row;
    Ok(ModelConfigRow {
        id: row.try_get("id")?,
        tenant_id: TenantId::new(row.try_get("tenant_id")?),
        space_id: SpaceId::new(row.try_get("space_id")?),
        user_id: row.try_get::<Option<Uuid>, _>("user_id")?.map(UserId::new),
        scope: row.try_get("scope")?,
        name: row.try_get("name")?,
        provider: row.try_get("provider")?,
        base_url: row.try_get("base_url")?,
        models: row.try_get("models")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
        revoked_at: row.try_get("revoked_at")?,
    })
}

/// Inserts a model configuration and returns its redacted row.
pub async fn insert(tx: &mut TenantTx<'_>, new: NewModelConfig<'_>) -> Result<ModelConfigRow> {
    let id = Uuid::new_v4();
    let tenant_id = tx.tenant_id();
    let row = sqlx::query(&format!(
        "INSERT INTO model_configs
             (id, tenant_id, space_id, user_id, scope, name, provider, base_url,
              api_key_ciphertext, api_key_nonce, models)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
         RETURNING {REDACTED_COLUMNS}"
    ))
    .bind(id)
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.user_id.map(UserId::into_inner))
    .bind(new.scope)
    .bind(new.name)
    .bind(new.provider)
    .bind(new.base_url)
    .bind(new.ciphertext)
    .bind(new.nonce)
    .bind(new.models)
    .fetch_one(tx.conn())
    .await?;
    row_from_pg(&row)
}

/// Lists live team configurations for the given spaces.
pub async fn list_team_for_spaces(
    tx: &mut TenantTx<'_>,
    space_ids: &[SpaceId],
) -> Result<Vec<ModelConfigRow>> {
    if space_ids.is_empty() {
        return Ok(Vec::new());
    }
    let tenant_id = tx.tenant_id();
    let ids: Vec<Uuid> = space_ids.iter().map(|id| id.into_inner()).collect();
    let rows = sqlx::query(&format!(
        "SELECT {REDACTED_COLUMNS}
           FROM model_configs
          WHERE tenant_id = $1
            AND scope = 'team'
            AND space_id = ANY($2)
            AND revoked_at IS NULL
          ORDER BY created_at DESC, id
          LIMIT $3"
    ))
    .bind(tenant_id.into_inner())
    .bind(ids)
    .bind(MAX_LIST_LIMIT)
    .fetch_all(tx.conn())
    .await?;
    rows.iter().map(row_from_pg).collect()
}

/// Lists live personal configurations for one user in one space.
pub async fn list_personal(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
) -> Result<Vec<ModelConfigRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query(&format!(
        "SELECT {REDACTED_COLUMNS}
           FROM model_configs
          WHERE tenant_id = $1
            AND scope = 'personal'
            AND space_id = $2
            AND user_id = $3
            AND revoked_at IS NULL
          ORDER BY created_at DESC, id
          LIMIT $4"
    ))
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .bind(MAX_LIST_LIMIT)
    .fetch_all(tx.conn())
    .await?;
    rows.iter().map(row_from_pg).collect()
}

/// Loads one live configuration by id.
pub async fn get(tx: &mut TenantTx<'_>, id: Uuid) -> Result<ModelConfigRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query(&format!(
        "SELECT {REDACTED_COLUMNS}
           FROM model_configs
          WHERE tenant_id = $1 AND id = $2 AND revoked_at IS NULL"
    ))
    .bind(tenant_id.into_inner())
    .bind(id)
    .fetch_optional(tx.conn())
    .await?
    .ok_or_else(|| StoreError::not_found("model_config", id))?;
    row_from_pg(&row)
}

/// Loads one live configuration including its encrypted token.
pub async fn get_secret(tx: &mut TenantTx<'_>, id: Uuid) -> Result<ModelConfigSecret> {
    use sqlx::Row;
    let tenant_id = tx.tenant_id();
    let row = sqlx::query(&format!(
        "SELECT {REDACTED_COLUMNS}, api_key_ciphertext, api_key_nonce
           FROM model_configs
          WHERE tenant_id = $1 AND id = $2 AND revoked_at IS NULL"
    ))
    .bind(tenant_id.into_inner())
    .bind(id)
    .fetch_optional(tx.conn())
    .await?
    .ok_or_else(|| StoreError::not_found("model_config", id))?;
    Ok(ModelConfigSecret {
        row: row_from_pg(&row)?,
        ciphertext: row.try_get("api_key_ciphertext")?,
        nonce: row.try_get("api_key_nonce")?,
    })
}

/// Returns whether a configuration is visible to `user_id` in `space_id`.
pub async fn is_accessible(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    space_id: SpaceId,
    user_id: Option<UserId>,
) -> Result<bool> {
    let Some(row) = sqlx::query(&format!(
        "SELECT {REDACTED_COLUMNS}
           FROM model_configs
          WHERE tenant_id = $1 AND id = $2 AND revoked_at IS NULL"
    ))
    .bind(tx.tenant_id().into_inner())
    .bind(id)
    .fetch_optional(tx.conn())
    .await?
    else {
        return Ok(false);
    };
    let row = row_from_pg(&row)?;
    if row.scope == "personal" {
        return Ok(row.space_id == space_id && row.user_id == user_id);
    }
    if row.scope != "team" {
        return Ok(false);
    }
    Ok(effective_space_ids(tx, space_id)
        .await?
        .contains(&row.space_id))
}

/// Returns the effective ancestor space ids for model configuration inheritance.
pub async fn effective_space_ids(tx: &mut TenantTx<'_>, space_id: SpaceId) -> Result<Vec<SpaceId>> {
    let chain = effective_chain(spaces::ancestors(tx, space_id).await?);
    Ok(chain.into_iter().map(|space| space.id).collect())
}

/// Updates one live configuration.
pub async fn update(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    update: ModelConfigUpdate<'_>,
) -> Result<ModelConfigRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query(&format!(
        "UPDATE model_configs
            SET name = $3,
                provider = $4,
                base_url = $5,
                models = $6,
                api_key_ciphertext = COALESCE($7, api_key_ciphertext),
                api_key_nonce = COALESCE($8, api_key_nonce),
                updated_at = now()
          WHERE tenant_id = $1 AND id = $2 AND revoked_at IS NULL
         RETURNING {REDACTED_COLUMNS}"
    ))
    .bind(tenant_id.into_inner())
    .bind(id)
    .bind(update.name)
    .bind(update.provider)
    .bind(update.base_url)
    .bind(update.models)
    .bind(update.ciphertext)
    .bind(update.nonce)
    .fetch_optional(tx.conn())
    .await?
    .ok_or_else(|| StoreError::not_found("model_config", id))?;
    row_from_pg(&row)
}

/// Revokes a configuration.
pub async fn revoke(tx: &mut TenantTx<'_>, id: Uuid) -> Result<ModelConfigRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query(&format!(
        "UPDATE model_configs
            SET revoked_at = COALESCE(revoked_at, now()), updated_at = now()
          WHERE tenant_id = $1 AND id = $2
         RETURNING {REDACTED_COLUMNS}"
    ))
    .bind(tenant_id.into_inner())
    .bind(id)
    .fetch_optional(tx.conn())
    .await?
    .ok_or_else(|| StoreError::not_found("model_config", id))?;
    row_from_pg(&row)
}

fn effective_chain(mut chain: Vec<crate::models::SpaceRow>) -> Vec<crate::models::SpaceRow> {
    let start = chain
        .iter()
        .rposition(|space| !space.inherit_from_parent)
        .unwrap_or(0);
    chain.drain(..start);
    chain
}
