//! Typed external-message connectors. Secrets are encrypted by the gateway
//! and never included in list rows.

use chrono::{DateTime, Utc};
use lanting_types::{SpaceId, TenantId, UserId};
use serde::Serialize;
use sqlx::FromRow;
use uuid::Uuid;

use crate::Store;
use crate::error::{Result, StoreError};

/// Non-secret metadata for a Feishu bot binding.
#[derive(Clone, Debug, Serialize, FromRow)]
pub struct FeishuBotRow {
    pub id: Uuid,
    pub connector_id: Uuid,
    pub space_id: Uuid,
    pub agent_id: Option<Uuid>,
    pub app_id: String,
    pub allowed_modes: Vec<String>,
    pub enabled: bool,
    pub lease_owner: Option<String>,
    pub lease_expires_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Runtime bot data including the encrypted application secret.
pub struct FeishuBotRuntimeRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub space_id: SpaceId,
    pub connector_id: Uuid,
    pub app_id: String,
    pub app_secret_ciphertext: Vec<u8>,
    pub app_secret_nonce: Vec<u8>,
    pub allowed_modes: Vec<String>,
}

/// Consumed OAuth state for linking one Feishu identity.
pub struct ConnectorOAuthState {
    pub tenant_id: TenantId,
    pub space_id: SpaceId,
    pub bot_id: Uuid,
    pub user_id: UserId,
}

impl Store {
    /// Creates a short-lived OAuth state after checking that the caller is a
    /// current member of the bot's space.
    pub async fn create_connector_oauth_state(
        &self,
        state_hash: &str,
        tenant_id: TenantId,
        space_id: SpaceId,
        bot_id: Uuid,
        user_id: UserId,
        expires_at: chrono::DateTime<Utc>,
    ) -> Result<()> {
        let mut tx = self.begin_tenant(tenant_id).await?;
        let changed = sqlx::query(
            "INSERT INTO connector_oauth_states
                 (state_hash, tenant_id, space_id, bot_id, user_id, expires_at)
             SELECT $1, b.tenant_id, b.space_id, b.id, $5, $6
               FROM connector_bots b
               JOIN memberships m
                 ON m.tenant_id = b.tenant_id
                AND m.space_id = b.space_id
                AND m.user_id = $5
              WHERE b.tenant_id = $2 AND b.space_id = $3 AND b.id = $4",
        )
        .bind(state_hash)
        .bind(tenant_id.into_inner())
        .bind(space_id.into_inner())
        .bind(bot_id)
        .bind(user_id.into_inner())
        .bind(expires_at)
        .execute(tx.conn())
        .await?
        .rows_affected();
        if changed == 0 {
            return Err(StoreError::not_found("feishu_bot", bot_id));
        }
        tx.commit().await?;
        Ok(())
    }

    /// Atomically consumes a valid OAuth state before exchanging its code.
    pub async fn consume_connector_oauth_state(
        &self,
        state_hash: &str,
    ) -> Result<Option<ConnectorOAuthState>> {
        let row = sqlx::query_as::<_, (Uuid, Uuid, Uuid, Uuid)>(
            "DELETE FROM connector_oauth_states
              WHERE state_hash = $1 AND expires_at > now()
             RETURNING tenant_id, space_id, bot_id, user_id",
        )
        .bind(state_hash)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|(tenant, space, bot, user)| ConnectorOAuthState {
            tenant_id: TenantId::new(tenant),
            space_id: SpaceId::new(space),
            bot_id: bot,
            user_id: UserId::new(user),
        }))
    }

    /// Lists enabled bots for the worker. Secrets stay encrypted until a
    /// short-lived long connection starts.
    pub async fn list_feishu_runtime_bots(
        &self,
        tenant_id: TenantId,
    ) -> Result<Vec<FeishuBotRuntimeRow>> {
        let mut tx = self.begin_tenant(tenant_id).await?;
        let rows = sqlx::query_as::<
            _,
            (
                Uuid,
                Uuid,
                Uuid,
                Uuid,
                String,
                Vec<u8>,
                Vec<u8>,
                Vec<String>,
            ),
        >(
            "SELECT id, tenant_id, space_id, connector_id, app_id,
                    app_secret_ciphertext, app_secret_nonce, allowed_modes
               FROM connector_bots
              WHERE tenant_id = $1 AND enabled
              ORDER BY created_at",
        )
        .bind(tenant_id.into_inner())
        .fetch_all(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(rows
            .into_iter()
            .map(
                |(
                    id,
                    tenant_id,
                    space_id,
                    connector_id,
                    app_id,
                    app_secret_ciphertext,
                    app_secret_nonce,
                    allowed_modes,
                )| FeishuBotRuntimeRow {
                    id,
                    tenant_id,
                    space_id: SpaceId::new(space_id),
                    connector_id,
                    app_id,
                    app_secret_ciphertext,
                    app_secret_nonce,
                    allowed_modes,
                },
            )
            .collect())
    }

    /// Resolves the explicitly linked user and verifies current membership.
    pub async fn feishu_route_context(
        &self,
        tenant_id: TenantId,
        bot_id: Uuid,
        external_user_id: &str,
        space_id: SpaceId,
    ) -> Result<Option<UserId>> {
        let mut tx = self.begin_tenant(tenant_id).await?;
        let user_id: Option<Uuid> = sqlx::query_scalar(
            "SELECT user_id FROM connector_identities
              WHERE tenant_id = $1 AND connector_bot_id = $2
                AND external_user_id = $3",
        )
        .bind(tenant_id.into_inner())
        .bind(bot_id)
        .bind(external_user_id)
        .fetch_optional(tx.conn())
        .await?;
        let Some(user_id) = user_id else {
            tx.commit().await?;
            return Ok(None);
        };
        let user = UserId::new(user_id);
        let member = crate::memberships::get(&mut tx, space_id, user)
            .await?
            .is_some();
        tx.commit().await?;
        Ok(member.then_some(user))
    }

    /// Records one event idempotently, maps its chat/thread to a persistent
    /// session and makes the bound connector task due immediately.
    #[allow(clippy::too_many_arguments)]
    pub async fn prepare_feishu_run(
        &self,
        tenant_id: TenantId,
        bot: &FeishuBotRuntimeRow,
        external_message_id: &str,
        external_chat_id: &str,
        external_thread: &str,
        user_id: UserId,
        text: &str,
    ) -> Result<Option<Uuid>> {
        let mut tx = self.begin_tenant(tenant_id).await?;
        let inserted = sqlx::query(
            "INSERT INTO connector_events
                 (connector_bot_id, tenant_id, external_message_id,
                  external_chat_id, external_thread, status)
             VALUES ($1, $2, $3, $4, $5, 'running')
             ON CONFLICT (connector_bot_id, external_message_id)
             DO UPDATE SET status = 'running',
                           error = NULL,
                           updated_at = now()
              WHERE connector_events.status = 'failed'",
        )
        .bind(bot.id)
        .bind(tenant_id.into_inner())
        .bind(external_message_id)
        .bind(external_chat_id)
        .bind(external_thread)
        .execute(tx.conn())
        .await?
        .rows_affected();
        if inserted == 0 {
            tx.commit().await?;
            return Ok(None);
        }
        let existing: Option<Uuid> = sqlx::query_scalar(
            "SELECT session_id FROM connector_sessions
              WHERE connector_bot_id = $1 AND external_chat_id = $2
                AND external_thread = $3",
        )
        .bind(bot.id)
        .bind(external_chat_id)
        .bind(external_thread)
        .fetch_optional(tx.conn())
        .await?;
        let session_id = match existing {
            Some(session_id) => lanting_types::SessionId::new(session_id),
            None => {
                let session = crate::sessions::create(
                    &mut tx,
                    crate::sessions::NewSession {
                        space_id: bot.space_id,
                        project_id: None,
                        title: "飞书会话",
                        temporary: false,
                        group_chat: false,
                        created_by_user_id: Some(user_id),
                    },
                )
                .await?;
                sqlx::query(
                    "INSERT INTO connector_sessions
                         (connector_bot_id, tenant_id, space_id,
                          external_chat_id, external_thread, session_id)
                     VALUES ($1, $2, $3, $4, $5, $6)",
                )
                .bind(bot.id)
                .bind(tenant_id.into_inner())
                .bind(bot.space_id.into_inner())
                .bind(external_chat_id)
                .bind(external_thread)
                .bind(session.id.into_inner())
                .execute(tx.conn())
                .await?;
                session.id
            }
        };
        sqlx::query(
            "UPDATE scheduled_tasks
                SET prompt = $4,
                    user_id = $5,
                    session_id = $6,
                    next_run_at = now(),
                    enabled = true,
                    updated_at = now()
              WHERE tenant_id = $1 AND id = $2 AND space_id = $3",
        )
        .bind(tenant_id.into_inner())
        .bind(bot.connector_id)
        .bind(bot.space_id.into_inner())
        .bind(text)
        .bind(user_id.into_inner())
        .bind(session_id.into_inner())
        .execute(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(Some(bot.connector_id))
    }

    /// Finishes one deduplicated connector event.
    pub async fn finish_feishu_event(
        &self,
        tenant_id: TenantId,
        bot_id: Uuid,
        external_message_id: &str,
        reply_message_id: Option<&str>,
        error: Option<&str>,
    ) -> Result<()> {
        let mut tx = self.begin_tenant(tenant_id).await?;
        sqlx::query(
            "UPDATE connector_events
                SET status = $4,
                    reply_message_id = $5,
                    error = $6,
                    updated_at = now()
              WHERE tenant_id = $1 AND connector_bot_id = $2
                AND external_message_id = $3",
        )
        .bind(tenant_id.into_inner())
        .bind(bot_id)
        .bind(external_message_id)
        .bind(if error.is_some() { "failed" } else { "replied" })
        .bind(reply_message_id)
        .bind(error)
        .execute(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Persists the encrypted app secret for a connector task.
    #[allow(clippy::too_many_arguments)]
    pub async fn create_feishu_bot(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        connector_id: Uuid,
        agent_id: Option<Uuid>,
        app_id: &str,
        secret_ciphertext: &[u8],
        secret_nonce: &[u8],
        allowed_modes: &[String],
        created_by: UserId,
    ) -> Result<FeishuBotRow> {
        let mut tx = self.begin_tenant(tenant_id).await?;
        let row = sqlx::query_as::<_, FeishuBotRow>(
            "INSERT INTO connector_bots
                 (id, tenant_id, space_id, connector_id, agent_id, app_id,
                  app_secret_ciphertext, app_secret_nonce, allowed_modes,
                  created_by_user_id)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
             RETURNING id, connector_id, space_id, agent_id, app_id,
                       allowed_modes, enabled, lease_owner, lease_expires_at,
                       created_at, updated_at",
        )
        .bind(Uuid::new_v4())
        .bind(tenant_id.into_inner())
        .bind(space_id.into_inner())
        .bind(connector_id)
        .bind(agent_id)
        .bind(app_id.trim())
        .bind(secret_ciphertext)
        .bind(secret_nonce)
        .bind(allowed_modes)
        .bind(created_by.into_inner())
        .fetch_one(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(row)
    }

    /// Lists Feishu bots in the active space.
    pub async fn list_feishu_bots(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<FeishuBotRow>> {
        let mut tx = self.begin_tenant(tenant_id).await?;
        let rows = sqlx::query_as::<_, FeishuBotRow>(
            "SELECT id, connector_id, space_id, agent_id, app_id,
                    allowed_modes, enabled, lease_owner, lease_expires_at,
                    created_at, updated_at
               FROM connector_bots
              WHERE tenant_id = $1 AND space_id = $2
              ORDER BY created_at DESC",
        )
        .bind(tenant_id.into_inner())
        .bind(space_id.into_inner())
        .fetch_all(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(rows)
    }

    /// Deletes a binding and its connector task.
    pub async fn delete_feishu_bot(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        bot_id: Uuid,
    ) -> Result<()> {
        let mut tx = self.begin_tenant(tenant_id).await?;
        let connector_id: Option<Uuid> = sqlx::query_scalar(
            "DELETE FROM connector_bots
              WHERE tenant_id = $1 AND space_id = $2 AND id = $3
             RETURNING connector_id",
        )
        .bind(tenant_id.into_inner())
        .bind(space_id.into_inner())
        .bind(bot_id)
        .fetch_optional(tx.conn())
        .await?;
        let connector_id =
            connector_id.ok_or_else(|| StoreError::not_found("feishu_bot", bot_id))?;
        sqlx::query("DELETE FROM scheduled_tasks WHERE tenant_id = $1 AND id = $2")
            .bind(tenant_id.into_inner())
            .bind(connector_id)
            .execute(tx.conn())
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Stores the explicit one-to-one mapping established through the bot's
    /// OAuth flow.
    pub async fn bind_feishu_identity(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        bot_id: Uuid,
        external_user_id: &str,
        user_id: UserId,
    ) -> Result<()> {
        let mut tx = self.begin_tenant(tenant_id).await?;
        let changed = sqlx::query(
            "INSERT INTO connector_identities
                 (connector_bot_id, tenant_id, external_user_id, user_id)
             SELECT b.id, b.tenant_id, $3, $4
               FROM connector_bots b
               JOIN memberships m
                 ON m.tenant_id = b.tenant_id
                AND m.space_id = b.space_id
                AND m.user_id = $4
              WHERE b.tenant_id = $2 AND b.space_id = $5 AND b.id = $1
             ON CONFLICT (connector_bot_id, external_user_id)
             DO UPDATE SET user_id = EXCLUDED.user_id",
        )
        .bind(bot_id)
        .bind(tenant_id.into_inner())
        .bind(external_user_id)
        .bind(user_id.into_inner())
        .bind(space_id.into_inner())
        .execute(tx.conn())
        .await?
        .rows_affected();
        if changed == 0 {
            return Err(StoreError::not_found("feishu_bot", bot_id));
        }
        tx.commit().await?;
        Ok(())
    }
}
