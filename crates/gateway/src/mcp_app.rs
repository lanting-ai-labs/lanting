//! Errors for MCP App Widget host tool calls.

use thiserror::Error;

/// Why an MCP App Widget tool call could not be completed.
#[derive(Debug, Error)]
pub enum McpAppCallError {
    /// The namespaced MCP tool name is malformed.
    #[error("invalid MCP App tool name: {0}")]
    InvalidName(String),
    /// The named MCP server does not exist in this space.
    #[error("MCP server not found: {0}")]
    NotFound(String),
    /// The server or tool is disabled for interactive calls.
    #[error("MCP App tool is not allowed: {0}")]
    NotAllowed(String),
    /// The server's approval policy requires an explicit run approval.
    #[error("MCP App tool requires approval: {0}")]
    ApprovalRequired(String),
    /// The current user has not connected OAuth for this server.
    #[error("MCP App OAuth connection required: {0}")]
    OAuthRequired(String),
    /// Credential decryption failed or the master key is unavailable.
    #[error("MCP App credential error: {0}")]
    Credential(String),
    /// The MCP server call failed.
    #[error("MCP App tool call failed: {0}")]
    Protocol(String),
    /// Persistence failed.
    #[error(transparent)]
    Store(#[from] lanting_store::StoreError),
}
