//! Gateway-level Agent Action OAuth orchestration types.

use chrono::{DateTime, Utc};
use lanting_store::{AgentId, StoreError};
use thiserror::Error;

/// Agent Action OAuth orchestration failure.
#[derive(Debug, Error)]
pub enum AgentActionOAuthError {
    /// Persistence failed.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// OAuth protocol exchange failed.
    #[error(transparent)]
    Protocol(#[from] lanting_mcp::oauth::McpOAuthError),
    /// OAuth is misconfigured or unavailable.
    #[error("{0}")]
    Config(String),
    /// The callback state is missing, expired or already consumed.
    #[error("invalid or expired OAuth state")]
    InvalidState,
}

/// Result of starting an Agent Action OAuth authorization.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AgentActionOAuthStart {
    /// Provider authorization URL to open in a browser.
    pub authorization_url: String,
    /// When the pending state expires.
    pub expires_at: DateTime<Utc>,
}

/// Result of completing an Agent Action OAuth authorization.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AgentActionOAuthCompletion {
    /// Agent owning the connected Action.
    pub agent_id: AgentId,
    /// Stable Action name.
    pub action_name: String,
    /// Agent display name.
    pub name: String,
    /// When the token was stored.
    pub connected_at: DateTime<Utc>,
}
