//! GitLab connection validation and gateway views.

use chrono::{DateTime, Utc};
use lanting_store::{GitLabConnectionRow, StoreError};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Default GitLab REST API base URL.
pub const DEFAULT_GITLAB_API_URL: &str = "https://gitlab.com/api/v4";
/// Environment variable overriding the GitLab REST API base URL.
pub const ENV_GITLAB_API_URL: &str = "LANTING_GITLAB_API_URL";

/// GitLab connection failures surfaced by the gateway.
#[derive(Debug, Error)]
pub enum GitLabConnectionError {
    /// Persistence failed.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// Deployment configuration or encryption is unavailable.
    #[error("{0}")]
    Config(String),
    /// GitLab rejected the supplied token.
    #[error("{0}")]
    Unauthorized(String),
    /// GitLab was unavailable or returned an invalid response.
    #[error("{0}")]
    Protocol(String),
}

/// One user's redacted GitLab connection state.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitLabConnectionView {
    /// Whether a token is connected.
    pub connected: bool,
    /// GitLab login, when connected.
    pub login: Option<String>,
    /// GitLab display name, when available.
    pub display_name: Option<String>,
    /// GitLab avatar URL, when available.
    pub avatar_url: Option<String>,
    /// Normalized GitLab API base URL.
    pub base_url: Option<String>,
    /// When the connection was first created.
    pub created_at: Option<DateTime<Utc>>,
    /// When the connection was last updated.
    pub updated_at: Option<DateTime<Utc>>,
}

impl GitLabConnectionView {
    /// Builds the response for a disconnected account.
    pub fn disconnected() -> Self {
        Self::default()
    }

    /// Builds a connected view from redacted persistence metadata.
    pub fn from_row(row: GitLabConnectionRow) -> Self {
        Self {
            connected: true,
            login: Some(row.login),
            display_name: (!row.display_name.is_empty()).then_some(row.display_name),
            avatar_url: (!row.avatar_url.is_empty()).then_some(row.avatar_url),
            base_url: Some(row.base_url),
            created_at: Some(row.created_at),
            updated_at: Some(row.updated_at),
        }
    }
}

/// GitLab profile returned by `GET /user`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitLabProfile {
    /// Account login.
    pub login: String,
    /// Optional display name.
    pub display_name: String,
    /// Optional avatar URL.
    pub avatar_url: String,
}

/// Reads the configured GitLab API base URL.
pub fn gitlab_api_url_from_env() -> String {
    std::env::var(ENV_GITLAB_API_URL)
        .ok()
        .map(|value| value.trim().trim_end_matches('/').to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_GITLAB_API_URL.to_owned())
}

/// Normalizes a GitLab web or API URL to the v4 API base.
pub fn normalize_gitlab_base_url(raw: &str) -> Result<String, GitLabConnectionError> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(GitLabConnectionError::Config(
            "GitLab URL is required".to_owned(),
        ));
    }
    let mut parsed = url::Url::parse(trimmed)
        .map_err(|_| GitLabConnectionError::Config("GitLab URL is invalid".to_owned()))?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(GitLabConnectionError::Config(
            "GitLab URL must be an http(s) URL without credentials, query or fragment".to_owned(),
        ));
    }
    let path = parsed.path().trim_end_matches('/');
    if path.is_empty() {
        parsed.set_path("/api/v4");
    } else if path != "/api/v4" {
        return Err(GitLabConnectionError::Config(
            "GitLab URL must be the site root or its /api/v4 endpoint".to_owned(),
        ));
    }
    Ok(parsed.to_string().trim_end_matches('/').to_owned())
}

/// Validates the supplied token and returns the authenticated GitLab profile.
pub async fn fetch_gitlab_profile(
    api_base_url: &str,
    token: &str,
) -> Result<GitLabProfile, GitLabConnectionError> {
    let token = token.trim();
    if token.is_empty() || token.chars().count() > 4096 {
        return Err(GitLabConnectionError::Config(
            "GitLab token must be between 1 and 4096 characters".to_owned(),
        ));
    }
    let base = api_base_url.trim().trim_end_matches('/');
    let parsed = url::Url::parse(base).map_err(|_| {
        GitLabConnectionError::Config("LANTING_GITLAB_API_URL is invalid".to_owned())
    })?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(GitLabConnectionError::Config(
            "LANTING_GITLAB_API_URL must be an http(s) URL without credentials".to_owned(),
        ));
    }
    let response = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|err| GitLabConnectionError::Protocol(err.to_string()))?
        .get(format!("{base}/user"))
        .header(reqwest::header::ACCEPT, "application/json")
        .header(reqwest::header::USER_AGENT, "lanting-gateway")
        .header("PRIVATE-TOKEN", token)
        .send()
        .await
        .map_err(|err| GitLabConnectionError::Protocol(err.to_string()))?;
    let status = response.status();
    let bytes = response.bytes().await.unwrap_or_default();
    if bytes.len() > 512 * 1024 {
        return Err(GitLabConnectionError::Protocol(
            "GitLab user response exceeded 512 KiB".to_owned(),
        ));
    }
    let body = String::from_utf8_lossy(&bytes);
    if matches!(status.as_u16(), 401 | 403) {
        return Err(GitLabConnectionError::Unauthorized(
            "GitLab rejected the supplied token".to_owned(),
        ));
    }
    if !status.is_success() {
        return Err(GitLabConnectionError::Protocol(format!(
            "GitLab user lookup failed ({status}): {}",
            body.chars().take(300).collect::<String>()
        )));
    }
    let value: serde_json::Value = serde_json::from_str(&body)
        .map_err(|err| GitLabConnectionError::Protocol(err.to_string()))?;
    let login = value
        .get("username")
        .or_else(|| value.get("login"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty() && value.chars().count() <= 200)
        .ok_or_else(|| {
            GitLabConnectionError::Protocol("GitLab response omitted a valid login".to_owned())
        })?
        .to_owned();
    let display_name = value
        .get("name")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .trim()
        .chars()
        .take(300)
        .collect();
    let avatar_url = value
        .get("avatar_url")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .trim()
        .chars()
        .take(2000)
        .collect();
    Ok(GitLabProfile {
        login,
        display_name,
        avatar_url,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_web_and_api_urls() {
        assert_eq!(
            normalize_gitlab_base_url("https://gitlab.com").unwrap(),
            "https://gitlab.com/api/v4"
        );
        assert_eq!(
            normalize_gitlab_base_url("https://gitlab.example.invalid/api/v4").unwrap(),
            "https://gitlab.example.invalid/api/v4"
        );
        assert!(normalize_gitlab_base_url("ftp://gitlab.example.invalid").is_err());
        assert!(normalize_gitlab_base_url("https://gitlab.com/group").is_err());
    }
}
