//! GitHub connection validation and gateway views.

use chrono::{DateTime, Utc};
use lanting_store::{GitHubConnectionRow, StoreError};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Default GitHub REST API base URL.
pub const DEFAULT_GITHUB_API_URL: &str = "https://api.github.com";
/// Environment variable overriding the GitHub REST API base URL.
pub const ENV_GITHUB_API_URL: &str = "LANTING_GITHUB_API_URL";

/// GitHub connection failures surfaced by the gateway.
#[derive(Debug, Error)]
pub enum GitHubConnectionError {
    /// Persistence failed.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// Deployment configuration or encryption is unavailable.
    #[error("{0}")]
    Config(String),
    /// GitHub rejected the supplied token.
    #[error("{0}")]
    Unauthorized(String),
    /// GitHub was unavailable or returned an invalid response.
    #[error("{0}")]
    Protocol(String),
}

/// One user's redacted GitHub connection state.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitHubConnectionView {
    /// Whether a token is connected.
    pub connected: bool,
    /// GitHub login, when connected.
    pub login: Option<String>,
    /// GitHub display name, when available.
    pub display_name: Option<String>,
    /// GitHub avatar URL, when available.
    pub avatar_url: Option<String>,
    /// Normalized GitHub REST API base URL.
    pub base_url: Option<String>,
    /// When the connection was first created.
    pub created_at: Option<DateTime<Utc>>,
    /// When the connection was last updated.
    pub updated_at: Option<DateTime<Utc>>,
}

impl GitHubConnectionView {
    /// Builds the response for a disconnected account.
    pub fn disconnected() -> Self {
        Self::default()
    }

    /// Builds a connected view from redacted persistence metadata.
    pub fn from_row(row: GitHubConnectionRow) -> Self {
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

/// GitHub profile returned by `GET /user`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubProfile {
    /// Account login.
    pub login: String,
    /// Optional display name.
    pub display_name: String,
    /// Optional avatar URL.
    pub avatar_url: String,
}

/// Reads the configured GitHub API base URL.
pub fn github_api_url_from_env() -> String {
    std::env::var(ENV_GITHUB_API_URL)
        .ok()
        .map(|value| value.trim().trim_end_matches('/').to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_GITHUB_API_URL.to_owned())
}

/// Normalizes a GitHub web or REST API URL to the REST API base.
pub fn normalize_github_base_url(raw: &str) -> Result<String, GitHubConnectionError> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(GitHubConnectionError::Config(
            "GitHub URL is required".to_owned(),
        ));
    }
    let mut parsed = url::Url::parse(trimmed)
        .map_err(|_| GitHubConnectionError::Config("GitHub URL is invalid".to_owned()))?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(GitHubConnectionError::Config(
            "GitHub URL must be an http(s) URL without credentials, query or fragment".to_owned(),
        ));
    }
    let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    let path = parsed.path().trim_end_matches('/');
    if host == "github.com" {
        return Ok(DEFAULT_GITHUB_API_URL.to_owned());
    }
    if host == "api.github.com" && path.is_empty() {
        return Ok(DEFAULT_GITHUB_API_URL.to_owned());
    }
    if path.is_empty() {
        parsed.set_path("/api/v3");
    } else if path != "/api/v3" {
        return Err(GitHubConnectionError::Config(
            "GitHub URL must be the site root or its /api/v3 endpoint".to_owned(),
        ));
    }
    Ok(parsed.to_string().trim_end_matches('/').to_owned())
}

/// Validates the supplied token and returns the authenticated GitHub profile.
pub async fn fetch_github_profile(
    api_base_url: &str,
    token: &str,
) -> Result<GitHubProfile, GitHubConnectionError> {
    let token = token.trim();
    if token.is_empty() || token.chars().count() > 4096 {
        return Err(GitHubConnectionError::Config(
            "GitHub token must be between 1 and 4096 characters".to_owned(),
        ));
    }
    let base = api_base_url.trim().trim_end_matches('/');
    let parsed = url::Url::parse(base).map_err(|_| {
        GitHubConnectionError::Config("LANTING_GITHUB_API_URL is invalid".to_owned())
    })?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(GitHubConnectionError::Config(
            "LANTING_GITHUB_API_URL must be an http(s) URL without credentials".to_owned(),
        ));
    }
    let response = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|err| GitHubConnectionError::Protocol(err.to_string()))?
        .get(format!("{base}/user"))
        .bearer_auth(token)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .header(reqwest::header::USER_AGENT, "lanting-gateway")
        .header("x-github-api-version", "2022-11-28")
        .send()
        .await
        .map_err(|err| GitHubConnectionError::Protocol(err.to_string()))?;
    let status = response.status();
    let bytes = response.bytes().await.unwrap_or_default();
    if bytes.len() > 512 * 1024 {
        return Err(GitHubConnectionError::Protocol(
            "GitHub user response exceeded 512 KiB".to_owned(),
        ));
    }
    let body = String::from_utf8_lossy(&bytes);
    if matches!(status.as_u16(), 401 | 403) {
        return Err(GitHubConnectionError::Unauthorized(
            "GitHub rejected the supplied token".to_owned(),
        ));
    }
    if !status.is_success() {
        return Err(GitHubConnectionError::Protocol(format!(
            "GitHub user lookup failed ({status}): {}",
            body.chars().take(300).collect::<String>()
        )));
    }
    let value: serde_json::Value = serde_json::from_str(&body)
        .map_err(|err| GitHubConnectionError::Protocol(err.to_string()))?;
    let login = value
        .get("login")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty() && value.chars().count() <= 200)
        .ok_or_else(|| {
            GitHubConnectionError::Protocol("GitHub response omitted a valid login".to_owned())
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
    Ok(GitHubProfile {
        login,
        display_name,
        avatar_url,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_public_and_enterprise_urls() {
        assert_eq!(
            normalize_github_base_url("https://github.com").unwrap(),
            "https://api.github.com"
        );
        assert_eq!(
            normalize_github_base_url("https://ghe.example.invalid").unwrap(),
            "https://ghe.example.invalid/api/v3"
        );
        assert_eq!(
            normalize_github_base_url("https://ghe.example.invalid/api/v3").unwrap(),
            "https://ghe.example.invalid/api/v3"
        );
        assert!(normalize_github_base_url("https://user:secret@github.com").is_err());
    }
}
