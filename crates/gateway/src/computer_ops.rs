//! HTTP client for `computerd` command and filesystem operations.

use async_trait::async_trait;
use lanting_computerd::browser::{BrowserRequest, BrowserResponse};
use lanting_computerd::ops::{ExecRequest, ExecResponse, FsContent, FsListing, FsWriteRequest};
use lanting_store::ComputerId;
use serde::Deserialize;

/// Environment variable holding the daemon HTTP URL template.
pub const ENV_COMPUTERD_HTTP_URL: &str = "LANTING_COMPUTERD_HTTP_URL";
/// Default daemon HTTP URL.
pub const DEFAULT_COMPUTERD_HTTP_URL: &str = "http://127.0.0.1:7777";

/// Error returned by a computer operations backend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComputerOpsError {
    /// HTTP status the gateway should return.
    pub status: u16,
    /// Stable error code.
    pub code: String,
    /// Human-readable message.
    pub message: String,
}

impl ComputerOpsError {
    fn unavailable(message: impl Into<String>) -> Self {
        Self {
            status: 503,
            code: "computer_daemon_unavailable".to_owned(),
            message: message.into(),
        }
    }
}

impl std::fmt::Display for ComputerOpsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ComputerOpsError {}

/// Operations exposed by a remote computer daemon.
#[async_trait]
pub trait ComputerOps: Send + Sync {
    /// Runs a shell command.
    async fn exec(
        &self,
        computer_id: ComputerId,
        request: ExecRequest,
    ) -> Result<ExecResponse, ComputerOpsError>;

    /// Lists a workspace directory.
    async fn list(
        &self,
        computer_id: ComputerId,
        path: &str,
    ) -> Result<FsListing, ComputerOpsError>;

    /// Reads a workspace file.
    async fn read(
        &self,
        computer_id: ComputerId,
        path: &str,
    ) -> Result<FsContent, ComputerOpsError>;

    /// Writes a workspace file.
    async fn write(
        &self,
        computer_id: ComputerId,
        request: FsWriteRequest,
    ) -> Result<(), ComputerOpsError>;

    /// Controls the headless browser inside a computer.
    async fn browser(
        &self,
        computer_id: ComputerId,
        request: BrowserRequest,
    ) -> Result<BrowserResponse, ComputerOpsError>;
}

/// HTTP implementation of [`ComputerOps`].
#[derive(Clone, Debug)]
pub struct HttpComputerOps {
    client: reqwest::Client,
    url_template: String,
}

#[derive(Debug, Deserialize)]
struct DaemonError {
    #[serde(default)]
    code: String,
    #[serde(default)]
    message: String,
}

impl HttpComputerOps {
    /// Builds a client for `url_template`; `{computer_id}` is substituted.
    pub fn new(url_template: impl Into<String>) -> Self {
        let mut headers = reqwest::header::HeaderMap::new();
        if let Ok(token) = std::env::var("LANTING_COMPUTERD_TOKEN") {
            let token = token.trim();
            if !token.is_empty()
                && let Ok(value) =
                    reqwest::header::HeaderValue::from_str(&format!("Bearer {token}"))
            {
                headers.insert(reqwest::header::AUTHORIZATION, value);
            }
        }
        Self {
            client: reqwest::Client::builder()
                .default_headers(headers)
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
            url_template: url_template.into(),
        }
    }

    /// Reads `LANTING_COMPUTERD_HTTP_URL` or uses the default.
    pub fn from_env() -> Self {
        let url = std::env::var(ENV_COMPUTERD_HTTP_URL)
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| DEFAULT_COMPUTERD_HTTP_URL.to_owned());
        Self::new(url)
    }

    fn url(&self, computer_id: ComputerId, path: &str) -> String {
        let base = self
            .url_template
            .replace("{computer_id}", &computer_id.to_string())
            .trim_end_matches('/')
            .to_owned();
        format!("{base}{path}")
    }

    async fn send_json<T: serde::de::DeserializeOwned>(
        &self,
        request: reqwest::RequestBuilder,
    ) -> Result<T, ComputerOpsError> {
        let response = request
            .send()
            .await
            .map_err(|err| ComputerOpsError::unavailable(err.to_string()))?;
        let status = response.status();
        if !status.is_success() {
            let parsed = response.json::<DaemonError>().await.unwrap_or(DaemonError {
                code: "computer_daemon_error".to_owned(),
                message: format!("computerd returned HTTP {}", status.as_u16()),
            });
            return Err(ComputerOpsError {
                status: status.as_u16(),
                code: if parsed.code.is_empty() {
                    "computer_daemon_error".to_owned()
                } else {
                    parsed.code
                },
                message: parsed.message,
            });
        }
        response
            .json::<T>()
            .await
            .map_err(|err| ComputerOpsError::unavailable(err.to_string()))
    }
}

#[async_trait]
impl ComputerOps for HttpComputerOps {
    async fn exec(
        &self,
        computer_id: ComputerId,
        request: ExecRequest,
    ) -> Result<ExecResponse, ComputerOpsError> {
        self.send_json(
            self.client
                .post(self.url(computer_id, "/exec"))
                .json(&request),
        )
        .await
    }

    async fn list(
        &self,
        computer_id: ComputerId,
        path: &str,
    ) -> Result<FsListing, ComputerOpsError> {
        self.send_json(
            self.client
                .get(self.url(computer_id, "/fs"))
                .query(&[("path", path)]),
        )
        .await
    }

    async fn read(
        &self,
        computer_id: ComputerId,
        path: &str,
    ) -> Result<FsContent, ComputerOpsError> {
        self.send_json(
            self.client
                .get(self.url(computer_id, "/fs/read"))
                .query(&[("path", path)]),
        )
        .await
    }

    async fn write(
        &self,
        computer_id: ComputerId,
        request: FsWriteRequest,
    ) -> Result<(), ComputerOpsError> {
        let response = self
            .client
            .put(self.url(computer_id, "/fs/write"))
            .json(&request)
            .send()
            .await
            .map_err(|err| ComputerOpsError::unavailable(err.to_string()))?;
        if response.status().is_success() {
            return Ok(());
        }
        let status = response.status();
        let parsed = response.json::<DaemonError>().await.unwrap_or(DaemonError {
            code: "computer_daemon_error".to_owned(),
            message: format!("computerd returned HTTP {}", status.as_u16()),
        });
        Err(ComputerOpsError {
            status: status.as_u16(),
            code: parsed.code,
            message: parsed.message,
        })
    }

    async fn browser(
        &self,
        computer_id: ComputerId,
        request: BrowserRequest,
    ) -> Result<BrowserResponse, ComputerOpsError> {
        self.send_json(
            self.client
                .post(self.url(computer_id, "/browser"))
                .json(&request),
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn the_url_template_substitutes_the_computer_id() {
        let ops = HttpComputerOps::new("http://computerd.example:7777/{computer_id}");
        let id = ComputerId::new(Uuid::from_u128(0x1234));
        assert_eq!(
            ops.url(id, "/exec"),
            format!("http://computerd.example:7777/{id}/exec")
        );
    }
}
