//! Persisted HTTP Action definitions and per-user OAuth grants.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use lanting_types::{SpaceId, TenantId, UserId};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::Row as _;

use crate::Store;
use crate::error::Result;
use crate::models::AgentId;
use crate::tx::TenantTx;

/// Location of one OpenAPI operation parameter.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AgentActionParameter {
    /// Parameter name.
    pub name: String,
    /// `path`, `query` or `header`.
    pub location: String,
    /// Optional description.
    #[serde(default)]
    pub description: Option<String>,
    /// Whether the parameter is required.
    #[serde(default)]
    pub required: bool,
    /// JSON Schema for the value.
    #[serde(default = "default_schema")]
    pub schema: Value,
}

fn default_schema() -> Value {
    json!({"type": "string"})
}

/// Authentication mode used by an Agent Action.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentActionAuthType {
    /// No authentication.
    #[default]
    None,
    /// `Authorization: Bearer <secret>`.
    Bearer,
    /// A custom API-key header or query parameter.
    ApiKey,
    /// OAuth 2.1 authorization-code + PKCE with a per-user grant.
    #[serde(rename = "oauth")]
    OAuth,
}

/// Sealed Action definition stored in `agents.actions`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct StoredAgentAction {
    /// Stable operation name; exposed as `action:<name>`.
    pub name: String,
    /// Description shown to the model.
    #[serde(default)]
    pub description: String,
    /// HTTP method.
    pub method: String,
    /// Absolute URL template.
    pub url: String,
    /// Path/query/header parameters.
    #[serde(default)]
    pub parameters: Vec<AgentActionParameter>,
    /// Optional JSON Schema for the request body.
    #[serde(default)]
    pub request_body: Option<Value>,
    /// Whether the request body is required.
    #[serde(default)]
    pub request_body_required: bool,
    /// Authentication mode.
    #[serde(default)]
    pub auth_type: AgentActionAuthType,
    /// Header or query parameter name for API-key authentication.
    #[serde(default)]
    pub auth_name: Option<String>,
    /// `header` or `query` for API-key authentication.
    #[serde(default)]
    pub auth_location: Option<String>,
    /// Base64 ciphertext of the authentication secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_ciphertext: Option<String>,
    /// Base64 nonce of the authentication secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_nonce: Option<String>,
    /// OAuth authorization endpoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth_authorization_url: Option<String>,
    /// OAuth token endpoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth_token_url: Option<String>,
    /// Registered OAuth client id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth_client_id: Option<String>,
    /// Base64 ciphertext of the optional OAuth client secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth_client_secret_ciphertext: Option<String>,
    /// Base64 nonce of the optional OAuth client secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth_client_secret_nonce: Option<String>,
    /// Scopes requested during authorization.
    #[serde(default)]
    pub oauth_scopes: Vec<String>,
    /// `default` (client credentials in the token form) or `basic`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth_token_exchange_method: Option<String>,
}

impl StoredAgentAction {
    /// Parses the JSON array stored on an Agent row.
    pub fn parse_list(value: &Value) -> Vec<Self> {
        serde_json::from_value(value.clone()).unwrap_or_default()
    }

    /// Serializes a list for the JSONB column.
    pub fn list_to_value(actions: &[Self]) -> Value {
        serde_json::to_value(actions).unwrap_or_else(|_| json!([]))
    }

    /// Whether an encrypted authentication secret is present.
    pub fn has_secret(&self) -> bool {
        self.secret_ciphertext.is_some() && self.secret_nonce.is_some()
    }

    /// Whether an encrypted OAuth client secret is present.
    pub fn has_oauth_client_secret(&self) -> bool {
        self.oauth_client_secret_ciphertext.is_some() && self.oauth_client_secret_nonce.is_some()
    }

    /// Returns a copy without credentials, used when installing shared Agents.
    pub fn without_secret(mut self) -> Self {
        self.secret_ciphertext = None;
        self.secret_nonce = None;
        self.oauth_client_secret_ciphertext = None;
        self.oauth_client_secret_nonce = None;
        self
    }

    fn oauth_binding(&self) -> Option<ActionOAuthBinding> {
        if self.auth_type != AgentActionAuthType::OAuth {
            return None;
        }
        Some(ActionOAuthBinding {
            authorization_url: self.oauth_authorization_url.clone(),
            token_url: self.oauth_token_url.clone(),
            client_id: self.oauth_client_id.clone(),
            client_secret_ciphertext: self.oauth_client_secret_ciphertext.clone(),
            client_secret_nonce: self.oauth_client_secret_nonce.clone(),
            scopes: self.oauth_scopes.clone(),
            token_exchange_method: self.oauth_token_exchange_method.clone(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ActionOAuthBinding {
    authorization_url: Option<String>,
    token_url: Option<String>,
    client_id: Option<String>,
    client_secret_ciphertext: Option<String>,
    client_secret_nonce: Option<String>,
    scopes: Vec<String>,
    token_exchange_method: Option<String>,
}

/// Pending Agent Action OAuth authorization state consumed by the callback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentActionOAuthState {
    /// Tenant of the Agent.
    pub tenant_id: TenantId,
    /// Space of the Agent.
    pub space_id: SpaceId,
    /// Agent whose Action is being connected.
    pub agent_id: AgentId,
    /// Stable Action name.
    pub action_name: String,
    /// User who started the flow.
    pub user_id: UserId,
    /// PKCE code verifier.
    pub code_verifier: String,
    /// Redirect URI registered with the authorization server.
    pub redirect_uri: String,
}

/// Fields required to create a pending Agent Action OAuth state.
#[derive(Clone, Debug)]
pub struct NewAgentActionOAuthState<'a> {
    /// SHA-256 hex digest of the random state parameter.
    pub state_hash: &'a str,
    /// Tenant of the Agent.
    pub tenant_id: TenantId,
    /// Space of the Agent.
    pub space_id: SpaceId,
    /// Agent whose Action is being connected.
    pub agent_id: AgentId,
    /// Stable Action name.
    pub action_name: &'a str,
    /// User who started the flow.
    pub user_id: UserId,
    /// PKCE code verifier.
    pub code_verifier: &'a str,
    /// Redirect URI registered with the authorization server.
    pub redirect_uri: &'a str,
    /// Expiry timestamp.
    pub expires_at: DateTime<Utc>,
}

impl Store {
    /// Stores a pending Agent Action OAuth state and prunes expired rows.
    pub async fn create_agent_action_oauth_state(
        &self,
        new: NewAgentActionOAuthState<'_>,
    ) -> Result<()> {
        sqlx::query("DELETE FROM agent_action_oauth_states WHERE expires_at <= now()")
            .execute(&self.pool)
            .await?;
        sqlx::query(
            "INSERT INTO agent_action_oauth_states
                 (state_hash, tenant_id, space_id, agent_id, action_name, user_id,
                  code_verifier, redirect_uri, expires_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(new.state_hash)
        .bind(new.tenant_id.into_inner())
        .bind(new.space_id.into_inner())
        .bind(new.agent_id.into_inner())
        .bind(new.action_name)
        .bind(new.user_id.into_inner())
        .bind(new.code_verifier)
        .bind(new.redirect_uri)
        .bind(new.expires_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Atomically consumes an unexpired Agent Action OAuth state.
    pub async fn consume_agent_action_oauth_state(
        &self,
        state_hash: &str,
    ) -> Result<Option<AgentActionOAuthState>> {
        let row = sqlx::query(
            "DELETE FROM agent_action_oauth_states
              WHERE state_hash = $1 AND expires_at > now()
             RETURNING tenant_id, space_id, agent_id, action_name, user_id,
                       code_verifier, redirect_uri",
        )
        .bind(state_hash)
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        Ok(Some(AgentActionOAuthState {
            tenant_id: TenantId::new(row.try_get("tenant_id")?),
            space_id: SpaceId::new(row.try_get("space_id")?),
            agent_id: AgentId::new(row.try_get("agent_id")?),
            action_name: row.try_get("action_name")?,
            user_id: UserId::new(row.try_get("user_id")?),
            code_verifier: row.try_get("code_verifier")?,
            redirect_uri: row.try_get("redirect_uri")?,
        }))
    }
}

/// Lists one user's sealed Action OAuth tokens in a space.
pub async fn list_agent_action_oauth(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
) -> Result<HashMap<(AgentId, String), Value>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query(
        "SELECT agent_id, action_name, oauth
           FROM agent_action_oauth_tokens
          WHERE tenant_id = $1 AND space_id = $2 AND user_id = $3",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    let mut credentials = HashMap::with_capacity(rows.len());
    for row in rows {
        credentials.insert(
            (
                AgentId::new(row.try_get("agent_id")?),
                row.try_get("action_name")?,
            ),
            row.try_get("oauth")?,
        );
    }
    Ok(credentials)
}

/// Lists one user's sealed Action OAuth tokens for one Agent.
pub async fn list_agent_action_oauth_for_agent(
    tx: &mut TenantTx<'_>,
    agent_id: AgentId,
    user_id: UserId,
) -> Result<HashMap<String, Value>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query(
        "SELECT action_name, oauth
           FROM agent_action_oauth_tokens
          WHERE tenant_id = $1 AND agent_id = $2 AND user_id = $3",
    )
    .bind(tenant_id.into_inner())
    .bind(agent_id.into_inner())
    .bind(user_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    let mut credentials = HashMap::with_capacity(rows.len());
    for row in rows {
        credentials.insert(row.try_get("action_name")?, row.try_get("oauth")?);
    }
    Ok(credentials)
}

/// Loads one user's sealed Action OAuth token.
pub async fn get_agent_action_oauth(
    tx: &mut TenantTx<'_>,
    agent_id: AgentId,
    action_name: &str,
    user_id: UserId,
) -> Result<Option<Value>> {
    let tenant_id = tx.tenant_id();
    sqlx::query_scalar::<_, Value>(
        "SELECT oauth
           FROM agent_action_oauth_tokens
          WHERE tenant_id = $1 AND agent_id = $2 AND action_name = $3 AND user_id = $4",
    )
    .bind(tenant_id.into_inner())
    .bind(agent_id.into_inner())
    .bind(action_name)
    .bind(user_id.into_inner())
    .fetch_optional(tx.conn())
    .await
    .map_err(Into::into)
}

/// Replaces one user's sealed Action OAuth token.
pub async fn set_agent_action_oauth(
    tx: &mut TenantTx<'_>,
    agent_id: AgentId,
    action_name: &str,
    user_id: UserId,
    oauth: &Value,
) -> Result<()> {
    let tenant_id = tx.tenant_id();
    let changed = sqlx::query(
        "INSERT INTO agent_action_oauth_tokens
             (tenant_id, space_id, agent_id, action_name, user_id, oauth)
         SELECT $1, a.space_id, a.id, $3, $4, $5
           FROM agents AS a
          WHERE a.tenant_id = $1 AND a.id = $2
         ON CONFLICT (tenant_id, agent_id, action_name, user_id)
         DO UPDATE SET oauth = EXCLUDED.oauth, updated_at = now()",
    )
    .bind(tenant_id.into_inner())
    .bind(agent_id.into_inner())
    .bind(action_name)
    .bind(user_id.into_inner())
    .bind(oauth)
    .execute(tx.conn())
    .await?
    .rows_affected();
    if changed == 0 {
        return Err(crate::StoreError::not_found("agent", agent_id));
    }
    Ok(())
}

/// Removes one user's Action OAuth token.
pub async fn delete_agent_action_oauth(
    tx: &mut TenantTx<'_>,
    agent_id: AgentId,
    action_name: &str,
    user_id: UserId,
) -> Result<()> {
    let tenant_id = tx.tenant_id();
    sqlx::query(
        "DELETE FROM agent_action_oauth_tokens
          WHERE tenant_id = $1 AND agent_id = $2 AND action_name = $3 AND user_id = $4",
    )
    .bind(tenant_id.into_inner())
    .bind(agent_id.into_inner())
    .bind(action_name)
    .bind(user_id.into_inner())
    .execute(tx.conn())
    .await?;
    Ok(())
}

async fn delete_agent_action_oauth_names(
    tx: &mut TenantTx<'_>,
    agent_id: AgentId,
    action_names: &[String],
) -> Result<()> {
    if action_names.is_empty() {
        return Ok(());
    }
    let tenant_id = tx.tenant_id();
    sqlx::query(
        "DELETE FROM agent_action_oauth_tokens
          WHERE tenant_id = $1 AND agent_id = $2 AND action_name = ANY($3)",
    )
    .bind(tenant_id.into_inner())
    .bind(agent_id.into_inner())
    .bind(action_names)
    .execute(tx.conn())
    .await?;
    Ok(())
}

async fn purge_agent_action_oauth(
    tx: &mut TenantTx<'_>,
    agent_id: AgentId,
    active_names: &[String],
) -> Result<()> {
    let tenant_id = tx.tenant_id();
    if active_names.is_empty() {
        sqlx::query(
            "DELETE FROM agent_action_oauth_tokens
              WHERE tenant_id = $1 AND agent_id = $2",
        )
        .bind(tenant_id.into_inner())
        .bind(agent_id.into_inner())
        .execute(tx.conn())
        .await?;
    } else {
        sqlx::query(
            "DELETE FROM agent_action_oauth_tokens
              WHERE tenant_id = $1 AND agent_id = $2
                AND NOT (action_name = ANY($3))",
        )
        .bind(tenant_id.into_inner())
        .bind(agent_id.into_inner())
        .bind(active_names)
        .execute(tx.conn())
        .await?;
    }
    Ok(())
}

/// Revokes grants whose OAuth binding changed and removes grants for deleted
/// or no-longer-OAuth Actions.
pub async fn reconcile_agent_action_oauth(
    tx: &mut TenantTx<'_>,
    agent_id: AgentId,
    before: &Value,
    after: &Value,
) -> Result<()> {
    let before = StoredAgentAction::parse_list(before);
    let after = StoredAgentAction::parse_list(after);
    let mut invalidated = Vec::new();
    for previous in &before {
        let current = after
            .iter()
            .find(|action| action.name == previous.name)
            .and_then(StoredAgentAction::oauth_binding);
        if previous.oauth_binding() != current {
            invalidated.push(previous.name.clone());
        }
    }
    invalidated.sort();
    invalidated.dedup();
    delete_agent_action_oauth_names(tx, agent_id, &invalidated).await?;
    let active = after
        .iter()
        .filter(|action| action.oauth_binding().is_some())
        .map(|action| action.name.clone())
        .collect::<Vec<_>>();
    purge_agent_action_oauth(tx, agent_id, &active).await
}
