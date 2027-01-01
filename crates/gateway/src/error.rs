//! HTTP error responses of the gateway.
//!
//! Every failure answers with a small JSON body carrying a stable machine
//! readable `code` plus a human readable `message`, which is what the NSH
//! client surfaces to the user.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use lanting_auth::AuthError;
use lanting_authz::{Action, Role};
use lanting_computer::ComputerError;
use lanting_store::StoreError;
use serde_json::json;

use crate::agent_builder::AgentDraftError;
use crate::agent_oauth::AgentActionOAuthError;
use crate::github::GitHubConnectionError;
use crate::gitlab::GitLabConnectionError;
use crate::mcp_app::McpAppCallError;
use crate::mcp_oauth::McpOAuthError;
use crate::predictions::PredictionError;
use crate::speech::SpeechError;
use crate::state::LockedChatError;
use crate::video::VideoError;

/// An error that maps onto an HTTP status and a stable code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApiError {
    /// HTTP status to answer with.
    pub status: StatusCode,
    /// Stable machine readable error code.
    pub code: String,
    /// Human readable explanation.
    pub message: String,
}

impl ApiError {
    /// Builds an error with an explicit status and code.
    pub fn new(status: StatusCode, code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            status,
            code: code.into(),
            message: message.into(),
        }
    }

    /// `400 Bad Request`.
    pub fn bad_request(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, code, message)
    }

    /// `403 Forbidden`, naming the role and the action that was refused.
    pub fn forbidden(role: Role, action: Action) -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            format!("role {role} may not perform {}", action.as_str()),
        )
    }

    /// `404 Not Found`.
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", message)
    }

    /// Builds a 401 response with a stable error code.
    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "unauthorized", message)
    }

    /// `500 Internal Server Error`.
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "internal_error", message)
    }
}

impl From<StoreError> for ApiError {
    fn from(err: StoreError) -> Self {
        if err.is_not_found() {
            Self::not_found(err.to_string())
        } else if err.is_conflict() {
            let message = err.to_string();
            let code = if message.contains("legal hold is active") {
                "legal_hold"
            } else {
                "conflict"
            };
            Self::new(StatusCode::CONFLICT, code, message)
        } else {
            tracing::error!(error = %err, "storage failure while serving a request");
            Self::internal("storage failure")
        }
    }
}

impl From<LockedChatError> for ApiError {
    fn from(err: LockedChatError) -> Self {
        match err {
            LockedChatError::Store(store) => Self::from(store),
            LockedChatError::PinNotConfigured => Self::new(
                StatusCode::CONFLICT,
                "locked_chat_pin_required",
                err.to_string(),
            ),
            LockedChatError::CurrentPinRequired => {
                Self::bad_request("current_locked_chat_pin_required", err.to_string())
            }
            LockedChatError::InvalidPin => {
                Self::bad_request("invalid_locked_chat_pin", err.to_string())
            }
            LockedChatError::Throttled(_) => Self::new(
                StatusCode::TOO_MANY_REQUESTS,
                "locked_chat_pin_throttled",
                err.to_string(),
            ),
        }
    }
}

impl From<AuthError> for ApiError {
    fn from(err: AuthError) -> Self {
        let (status, code) = match err {
            AuthError::MissingToken | AuthError::InvalidToken => {
                (StatusCode::UNAUTHORIZED, "unauthorized")
            }
            AuthError::Misconfigured => (StatusCode::INTERNAL_SERVER_ERROR, "internal_error"),
            AuthError::ProviderUnavailable => (StatusCode::SERVICE_UNAVAILABLE, "auth_unavailable"),
            AuthError::MembershipRequired => (StatusCode::FORBIDDEN, "membership_required"),
            AuthError::Forbidden => (StatusCode::FORBIDDEN, "forbidden"),
            AuthError::PasswordChangeRequired => {
                (StatusCode::FORBIDDEN, "password_change_required")
            }
            AuthError::SetupRequired => (StatusCode::FORBIDDEN, "setup_required"),
        };
        Self::new(status, code, err.to_string())
    }
}

impl From<ComputerError> for ApiError {
    fn from(err: ComputerError) -> Self {
        match err {
            ComputerError::Store(store_err) => Self::from(store_err),
            other => {
                let (status, code) = match &other {
                    ComputerError::NotFound(_) => (StatusCode::NOT_FOUND, "not_found"),
                    ComputerError::QuotaExceeded { .. } => {
                        (StatusCode::CONFLICT, "computer_quota_exceeded")
                    }
                    ComputerError::IllegalTransition { .. } => {
                        (StatusCode::CONFLICT, "invalid_state")
                    }
                    ComputerError::InvalidSpec(_) => {
                        (StatusCode::BAD_REQUEST, "invalid_computer_spec")
                    }
                    ComputerError::Runtime(_) => (
                        StatusCode::SERVICE_UNAVAILABLE,
                        "computer_runtime_unavailable",
                    ),
                    ComputerError::Store(_) => unreachable!("handled above"),
                };
                Self::new(status, code, other.to_string())
            }
        }
    }
}

impl From<SpeechError> for ApiError {
    fn from(err: SpeechError) -> Self {
        match err {
            SpeechError::Store(store_err) => Self::from(store_err),
            SpeechError::NotConfigured => Self::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "speech_not_configured",
                err.to_string(),
            ),
            SpeechError::Credential(_) => Self::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "speech_unavailable",
                err.to_string(),
            ),
            SpeechError::Provider(_) => Self::new(
                StatusCode::BAD_GATEWAY,
                "speech_provider_error",
                err.to_string(),
            ),
        }
    }
}

impl From<McpOAuthError> for ApiError {
    fn from(err: McpOAuthError) -> Self {
        match err {
            McpOAuthError::Store(store_err) => Self::from(store_err),
            McpOAuthError::Protocol(protocol) => Self::new(
                StatusCode::BAD_GATEWAY,
                "mcp_oauth_failed",
                protocol.to_string(),
            ),
            McpOAuthError::Config(message) => {
                Self::new(StatusCode::CONFLICT, "mcp_oauth_unavailable", message)
            }
            McpOAuthError::InvalidState => Self::new(
                StatusCode::BAD_REQUEST,
                "mcp_oauth_invalid_state",
                err.to_string(),
            ),
        }
    }
}

impl From<GitHubConnectionError> for ApiError {
    fn from(err: GitHubConnectionError) -> Self {
        match err {
            GitHubConnectionError::Store(store_err) => Self::from(store_err),
            GitHubConnectionError::Config(message) => {
                Self::new(StatusCode::CONFLICT, "github_unavailable", message)
            }
            GitHubConnectionError::Unauthorized(message) => {
                Self::bad_request("github_token_rejected", message)
            }
            GitHubConnectionError::Protocol(message) => {
                Self::new(StatusCode::BAD_GATEWAY, "github_unavailable", message)
            }
        }
    }
}

impl From<GitLabConnectionError> for ApiError {
    fn from(err: GitLabConnectionError) -> Self {
        match err {
            GitLabConnectionError::Store(store_err) => Self::from(store_err),
            GitLabConnectionError::Config(message) => {
                Self::new(StatusCode::CONFLICT, "gitlab_unavailable", message)
            }
            GitLabConnectionError::Unauthorized(message) => {
                Self::bad_request("gitlab_token_rejected", message)
            }
            GitLabConnectionError::Protocol(message) => {
                Self::new(StatusCode::BAD_GATEWAY, "gitlab_unavailable", message)
            }
        }
    }
}

impl From<McpAppCallError> for ApiError {
    fn from(err: McpAppCallError) -> Self {
        match err {
            McpAppCallError::Store(store_err) => Self::from(store_err),
            McpAppCallError::InvalidName(message) => {
                Self::bad_request("invalid_mcp_app_tool", message)
            }
            McpAppCallError::NotFound(message) => Self::not_found(message),
            McpAppCallError::NotAllowed(message) => {
                Self::new(StatusCode::FORBIDDEN, "mcp_app_tool_forbidden", message)
            }
            McpAppCallError::ApprovalRequired(message) => {
                Self::new(StatusCode::FORBIDDEN, "mcp_app_approval_required", message)
            }
            McpAppCallError::OAuthRequired(message) => {
                Self::new(StatusCode::FORBIDDEN, "mcp_app_oauth_required", message)
            }
            McpAppCallError::Credential(message) => Self::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "mcp_app_credential_error",
                message,
            ),
            McpAppCallError::Protocol(message) => {
                Self::new(StatusCode::BAD_GATEWAY, "mcp_app_tool_failed", message)
            }
        }
    }
}

impl From<AgentActionOAuthError> for ApiError {
    fn from(err: AgentActionOAuthError) -> Self {
        match err {
            AgentActionOAuthError::Store(store_err) => Self::from(store_err),
            AgentActionOAuthError::Protocol(protocol) => Self::new(
                StatusCode::BAD_GATEWAY,
                "agent_action_oauth_failed",
                protocol.to_string(),
            ),
            AgentActionOAuthError::Config(message) => Self::new(
                StatusCode::CONFLICT,
                "agent_action_oauth_unavailable",
                message,
            ),
            AgentActionOAuthError::InvalidState => Self::new(
                StatusCode::BAD_REQUEST,
                "agent_action_oauth_invalid_state",
                err.to_string(),
            ),
        }
    }
}

impl From<AgentDraftError> for ApiError {
    fn from(err: AgentDraftError) -> Self {
        match err {
            AgentDraftError::Store(store_err) => Self::from(store_err),
            AgentDraftError::InvalidInput(message) => {
                Self::bad_request("invalid_agent_builder_input", message)
            }
            AgentDraftError::NotConfigured(message) => Self::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "agent_builder_not_configured",
                message,
            ),
            AgentDraftError::Credential(message) => Self::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "agent_builder_credential_error",
                message,
            ),
            AgentDraftError::Provider(message) => Self::new(
                StatusCode::BAD_GATEWAY,
                "agent_builder_provider_error",
                message,
            ),
            AgentDraftError::InvalidOutput(message) => Self::new(
                StatusCode::BAD_GATEWAY,
                "agent_builder_invalid_output",
                message,
            ),
        }
    }
}

impl From<PredictionError> for ApiError {
    fn from(err: PredictionError) -> Self {
        match err {
            PredictionError::Store(store_err) => Self::from(store_err),
            PredictionError::InvalidInput(message) => {
                Self::bad_request("invalid_prediction_input", message)
            }
            PredictionError::NotConfigured(message) => Self::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "prediction_not_configured",
                message,
            ),
            PredictionError::Credential(message) => Self::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "prediction_credential_error",
                message,
            ),
            PredictionError::Provider(message) => Self::new(
                StatusCode::BAD_GATEWAY,
                "prediction_provider_error",
                message,
            ),
            PredictionError::InvalidOutput(message) => Self::new(
                StatusCode::BAD_GATEWAY,
                "prediction_invalid_output",
                message,
            ),
        }
    }
}

impl From<VideoError> for ApiError {
    fn from(err: VideoError) -> Self {
        match err {
            VideoError::InvalidInput(message) => {
                Self::bad_request("invalid_video_attachment", message)
            }
            VideoError::Unavailable(message) => Self::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "video_processor_unavailable",
                message,
            ),
            VideoError::Processing(message) => {
                Self::bad_request("video_processing_failed", message)
            }
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(json!({ "code": self.code, "message": self.message })),
        )
            .into_response()
    }
}
