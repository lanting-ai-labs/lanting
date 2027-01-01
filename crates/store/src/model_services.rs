//! Unified model service catalog.

use chrono::{DateTime, Utc};
use lanting_types::{SpaceId, TenantId, UserId};
use serde::Serialize;
use serde_json::Value;
use sqlx::FromRow;
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::{Store, model_configs};

/// Public metadata of an encrypted model service.
#[derive(Clone, Debug, Serialize, FromRow)]
pub struct ModelServiceRow {
    pub id: Uuid,
    pub tenant_id: Option<Uuid>,
    pub space_id: Option<Uuid>,
    pub user_id: Option<Uuid>,
    pub scope: String,
    pub name: String,
    pub provider: String,
    pub base_url: String,
    pub models: Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
}

/// New encrypted service supplied by the gateway.
pub struct NewModelService<'a> {
    pub scope: &'a str,
    pub name: &'a str,
    pub provider: &'a str,
    pub base_url: &'a str,
    pub models: Value,
    pub ciphertext: &'a [u8],
    pub nonce: &'a [u8],
}

/// Encrypted service data available only to the model resolver.
pub struct ModelServiceSecretRow {
    pub scope: String,
    pub user_id: Option<Uuid>,
    pub provider: String,
    pub base_url: String,
    pub ciphertext: Vec<u8>,
    pub nonce: Vec<u8>,
    pub models: Value,
}

const COLUMNS: &str = "
    id, tenant_id, space_id, user_id, scope, name, provider, base_url,
    models, created_at, updated_at, revoked_at
";

impl Store {
    /// Loads one accessible service and its encrypted credential for a run.
    pub async fn get_model_service_secret(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        actor_user_id: Option<UserId>,
        service_id: Uuid,
    ) -> Result<Option<ModelServiceSecretRow>> {
        let mut tx = self.begin_tenant(tenant_id).await?;
        let row = sqlx::query_as::<
            _,
            (
                String,
                Option<Uuid>,
                Option<Uuid>,
                String,
                String,
                Vec<u8>,
                Vec<u8>,
                Value,
            ),
        >(
            "SELECT scope, user_id, space_id, provider, base_url,
                    api_key_ciphertext, api_key_nonce, models
               FROM model_services
              WHERE id = $1 AND revoked_at IS NULL
                AND (
                    scope = 'platform'
                    OR tenant_id = $2
                )",
        )
        .bind(service_id)
        .bind(tenant_id.into_inner())
        .fetch_optional(tx.conn())
        .await?;
        let Some((scope, owner, service_space, provider, base_url, ciphertext, nonce, models)) =
            row
        else {
            tx.commit().await?;
            return Ok(None);
        };
        let effective_spaces = model_configs::effective_space_ids(&mut tx, space_id).await?;
        let accessible = match scope.as_str() {
            "platform" => true,
            "team" => service_space
                .map(SpaceId::new)
                .is_some_and(|space| effective_spaces.contains(&space)),
            "personal" => {
                actor_user_id.is_some()
                    && owner == actor_user_id.map(|id| id.into_inner())
                    && service_space.is_some_and(|space| space == space_id.into_inner())
            }
            _ => false,
        };
        tx.commit().await?;
        if !accessible {
            return Ok(None);
        }
        Ok(Some(ModelServiceSecretRow {
            scope,
            user_id: owner,
            provider,
            base_url,
            ciphertext,
            nonce,
            models,
        }))
    }

    /// Lists services the caller can use: platform, inherited/current team
    /// services, and the caller's personal services.
    pub async fn list_model_services(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
    ) -> Result<Vec<ModelServiceRow>> {
        let mut tx = self.begin_tenant(tenant_id).await?;
        let spaces = model_configs::effective_space_ids(&mut tx, space_id).await?;
        let ids = spaces
            .into_iter()
            .map(|space| space.into_inner())
            .collect::<Vec<_>>();
        let rows = sqlx::query_as::<_, ModelServiceRow>(&format!(
            "SELECT {COLUMNS}
               FROM model_services
              WHERE revoked_at IS NULL
                AND (
                    scope = 'platform'
                    OR (scope = 'team' AND space_id = ANY($1))
                    OR (scope = 'personal' AND user_id = $2 AND space_id = $1[1])
                )
              ORDER BY CASE scope
                           WHEN 'personal' THEN 1
                           WHEN 'team' THEN 2
                           ELSE 3
                       END,
                       name, id"
        ))
        .bind(&ids)
        .bind(user_id.into_inner())
        .fetch_all(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(rows)
    }

    /// Creates one service after the gateway has checked scope permission.
    pub async fn create_model_service(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        created_by: UserId,
        input: NewModelService<'_>,
    ) -> Result<ModelServiceRow> {
        let (tenant, space, owner) = match input.scope {
            "platform" => (None, None, None),
            "team" => (
                Some(tenant_id.into_inner()),
                Some(space_id.into_inner()),
                None,
            ),
            "personal" => (
                Some(tenant_id.into_inner()),
                Some(space_id.into_inner()),
                Some(user_id.into_inner()),
            ),
            _ => {
                return Err(StoreError::Conflict(
                    "model service scope must be platform, team or personal".to_owned(),
                ));
            }
        };
        let mut tx = self.begin_tenant(tenant_id).await?;
        let row = sqlx::query_as::<_, ModelServiceRow>(&format!(
            "INSERT INTO model_services
                 (id, tenant_id, space_id, user_id, scope, name, provider,
                  base_url, api_key_ciphertext, api_key_nonce, models,
                  created_by_user_id)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
             RETURNING {COLUMNS}"
        ))
        .bind(Uuid::new_v4())
        .bind(tenant)
        .bind(space)
        .bind(owner)
        .bind(input.scope)
        .bind(input.name.trim())
        .bind(input.provider.trim())
        .bind(input.base_url.trim())
        .bind(input.ciphertext)
        .bind(input.nonce)
        .bind(input.models)
        .bind(created_by.into_inner())
        .fetch_one(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(row)
    }

    /// Revokes a service after verifying ownership in the caller's scope.
    pub async fn revoke_model_service(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        service_id: Uuid,
    ) -> Result<()> {
        let mut tx = self.begin_tenant(tenant_id).await?;
        let changed = sqlx::query(
            "UPDATE model_services
                SET revoked_at = now(), updated_at = now()
              WHERE id = $1 AND revoked_at IS NULL
                AND (
                    scope = 'platform'
                    OR (scope = 'team' AND space_id = $2)
                    OR (scope = 'personal' AND space_id = $2 AND user_id = $3)
                )",
        )
        .bind(service_id)
        .bind(space_id.into_inner())
        .bind(user_id.into_inner())
        .execute(tx.conn())
        .await?
        .rows_affected();
        tx.commit().await?;
        if changed == 0 {
            return Err(StoreError::not_found("model_service", service_id));
        }
        Ok(())
    }
}
