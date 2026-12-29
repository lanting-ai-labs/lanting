//! Gateway-level MCP OAuth orchestration types.

use chrono::{DateTime, Utc};
use lanting_store::{McpServerId, StoreError};
use lanting_types::{SpaceId, TenantId, UserId};
use thiserror::Error;

/// MCP OAuth orchestration failure.
#[derive(Debug, Error)]
pub enum McpOAuthError {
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

/// Result of starting an MCP OAuth authorization.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct McpOAuthStart {
    /// Provider authorization URL to open in a browser.
    pub authorization_url: String,
    /// When the pending state expires.
    pub expires_at: DateTime<Utc>,
}

/// Inputs for starting one MCP OAuth authorization.
#[derive(Clone, Copy, Debug)]
pub struct McpOAuthStartInput<'a> {
    /// Tenant owning the MCP server.
    pub tenant_id: TenantId,
    /// Space containing the MCP server.
    pub space_id: SpaceId,
    /// User who will own the connected account.
    pub user_id: UserId,
    /// MCP server being connected.
    pub server_id: McpServerId,
    /// Public OAuth callback URI.
    pub redirect_uri: &'a str,
    /// Optional user-visible account label.
    pub label: Option<&'a str>,
    /// Optional non-secret account hint.
    pub account_hint: Option<&'a str>,
}

/// Result of completing an MCP OAuth authorization.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct McpOAuthCompletion {
    /// Connected MCP server.
    pub server_id: McpServerId,
    /// Server display name.
    pub name: String,
    /// Connection identifier created or refreshed by this flow.
    pub connection_id: uuid::Uuid,
    /// User-visible account label.
    pub connection_label: String,
    /// When the token was stored.
    pub connected_at: DateTime<Utc>,
}
