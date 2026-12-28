//! OAuth 2.1 discovery, dynamic client registration and token exchange for
//! streamable-HTTP MCP servers.

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use thiserror::Error;
use url::Url;

const OAUTH_HTTP_TIMEOUT: Duration = Duration::from_secs(20);
const CLIENT_NAME: &str = "Lanting";

/// MCP OAuth protocol failure.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum McpOAuthError {
    /// The MCP endpoint or a discovered URL is invalid.
    #[error("invalid OAuth URL: {0}")]
    InvalidUrl(String),
    /// OAuth discovery failed.
    #[error("OAuth discovery failed: {0}")]
    Discovery(String),
    /// Dynamic client registration failed.
    #[error("OAuth client registration failed: {0}")]
    Registration(String),
    /// Authorization-code exchange or refresh failed.
    #[error("OAuth token exchange failed: {0}")]
    Token(String),
    /// Transport failure while contacting the authorization server.
    #[error("OAuth transport error: {0}")]
    Transport(String),
}

/// OAuth metadata and sealed credentials persisted in `mcp_servers.oauth`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredOAuth {
    /// Whether this server uses OAuth.
    #[serde(default)]
    pub enabled: bool,
    /// Registered or configured OAuth client id.
    #[serde(default)]
    pub client_id: Option<String>,
    /// Base64 ciphertext of the optional client secret.
    #[serde(default)]
    pub client_secret_ciphertext: Option<String>,
    /// Base64 nonce of the optional client secret.
    #[serde(default)]
    pub client_secret_nonce: Option<String>,
    /// Authorization endpoint.
    #[serde(default)]
    pub authorization_endpoint: Option<String>,
    /// Token endpoint.
    #[serde(default)]
    pub token_endpoint: Option<String>,
    /// Dynamic client registration endpoint.
    #[serde(default)]
    pub registration_endpoint: Option<String>,
    /// Requested or advertised scopes.
    #[serde(default)]
    pub scopes: Vec<String>,
    /// How the client authenticates at the token endpoint.
    #[serde(default)]
    pub token_endpoint_auth_method: Option<String>,
    /// Base64 ciphertext of the access token.
    #[serde(default)]
    pub access_token_ciphertext: Option<String>,
    /// Base64 nonce of the access token.
    #[serde(default)]
    pub access_token_nonce: Option<String>,
    /// Base64 ciphertext of the refresh token.
    #[serde(default)]
    pub refresh_token_ciphertext: Option<String>,
    /// Base64 nonce of the refresh token.
    #[serde(default)]
    pub refresh_token_nonce: Option<String>,
    /// Token type, usually `Bearer`.
    #[serde(default)]
    pub token_type: Option<String>,
    /// Granted scope string.
    #[serde(default)]
    pub scope: Option<String>,
    /// Access token expiry as a Unix timestamp.
    #[serde(default)]
    pub expires_at: Option<i64>,
    /// When the token was connected, as a Unix timestamp.
    #[serde(default)]
    pub connected_at: Option<i64>,
}

impl StoredOAuth {
    /// Parses the JSON column, falling back to defaults on malformed data.
    pub fn from_value(value: &Value) -> Self {
        serde_json::from_value(value.clone()).unwrap_or_default()
    }

    /// Serializes the metadata for the JSON column.
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or_else(|_| json!({}))
    }

    /// Whether an encrypted access token is present.
    pub fn connected(&self) -> bool {
        self.access_token_ciphertext.is_some() && self.access_token_nonce.is_some()
    }

    /// Removes all user-specific credentials while preserving client
    /// registration and authorization-server metadata.
    pub fn clear_tokens(&mut self) {
        self.access_token_ciphertext = None;
        self.access_token_nonce = None;
        self.refresh_token_ciphertext = None;
        self.refresh_token_nonce = None;
        self.token_type = None;
        self.scope = None;
        self.expires_at = None;
        self.connected_at = None;
    }

    /// Copies only the user-specific credential fields from `other`.
    pub fn copy_tokens_from(&mut self, other: &Self) {
        self.access_token_ciphertext
            .clone_from(&other.access_token_ciphertext);
        self.access_token_nonce
            .clone_from(&other.access_token_nonce);
        self.refresh_token_ciphertext
            .clone_from(&other.refresh_token_ciphertext);
        self.refresh_token_nonce
            .clone_from(&other.refresh_token_nonce);
        self.token_type.clone_from(&other.token_type);
        self.scope.clone_from(&other.scope);
        self.expires_at = other.expires_at;
        self.connected_at = other.connected_at;
    }

    /// Returns a value containing only the user-specific credential fields.
    pub fn tokens_only(&self) -> Self {
        let mut tokens = Self::default();
        tokens.copy_tokens_from(self);
        tokens
    }
}

/// RFC 9728 protected-resource metadata subset.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ProtectedResourceMetadata {
    /// Authorization server issuers.
    #[serde(default)]
    pub authorization_servers: Vec<String>,
    /// Scopes supported by the resource.
    #[serde(default)]
    pub scopes_supported: Vec<String>,
}

/// RFC 8414 authorization-server metadata subset.
#[derive(Clone, Debug, Deserialize)]
pub struct AuthorizationServerMetadata {
    /// Issuer identifier.
    #[serde(default)]
    pub issuer: Option<String>,
    /// Authorization endpoint.
    pub authorization_endpoint: String,
    /// Token endpoint.
    pub token_endpoint: String,
    /// Dynamic client registration endpoint.
    #[serde(default)]
    pub registration_endpoint: Option<String>,
    /// Scopes supported by the authorization server.
    #[serde(default)]
    pub scopes_supported: Vec<String>,
    /// Supported PKCE methods.
    #[serde(default)]
    pub code_challenge_methods_supported: Vec<String>,
}

/// RFC 7591 dynamic client registration response subset.
#[derive(Clone, Debug, Deserialize)]
pub struct ClientRegistration {
    /// Issued client id.
    pub client_id: String,
    /// Optional issued client secret.
    #[serde(default)]
    pub client_secret: Option<String>,
    /// Token endpoint authentication method.
    #[serde(default)]
    pub token_endpoint_auth_method: Option<String>,
    /// Granted scope.
    #[serde(default)]
    pub scope: Option<String>,
}

/// OAuth token endpoint response.
#[derive(Clone, Debug, Deserialize)]
pub struct TokenResponse {
    /// Access token.
    pub access_token: String,
    /// Token type.
    #[serde(default)]
    pub token_type: Option<String>,
    /// Lifetime in seconds.
    #[serde(default)]
    pub expires_in: Option<i64>,
    /// Refresh token, when issued.
    #[serde(default)]
    pub refresh_token: Option<String>,
    /// Granted scope.
    #[serde(default)]
    pub scope: Option<String>,
}

/// Result of discovery and optional dynamic client registration.
#[derive(Clone, Debug)]
pub struct DiscoveredOAuth {
    /// Authorization server metadata.
    pub metadata: AuthorizationServerMetadata,
    /// Scopes to request.
    pub scopes: Vec<String>,
    /// Client id, configured or dynamically registered.
    pub client_id: String,
    /// Optional client secret from registration.
    pub client_secret: Option<String>,
    /// Token endpoint authentication method.
    pub token_endpoint_auth_method: Option<String>,
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(OAUTH_HTTP_TIMEOUT)
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

fn origin(url: &Url) -> String {
    url.origin().ascii_serialization()
}

fn checked_url(raw: &str) -> Result<Url, McpOAuthError> {
    let url = Url::parse(raw).map_err(|err| McpOAuthError::InvalidUrl(err.to_string()))?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url
            .host_str()
            .is_some_and(|host| host.eq_ignore_ascii_case("localhost"))
    {
        return Err(McpOAuthError::InvalidUrl(
            "OAuth URLs must be http(s) without credentials and must not target localhost"
                .to_owned(),
        ));
    }
    Ok(url)
}

async fn get_json<T: for<'de> Deserialize<'de>>(url: &str) -> Result<T, McpOAuthError> {
    checked_url(url)?;
    let response = client()
        .get(url)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|err| McpOAuthError::Transport(err.to_string()))?;
    if !response.status().is_success() {
        return Err(McpOAuthError::Discovery(format!(
            "{} answered {}",
            url,
            response.status()
        )));
    }
    response
        .json::<T>()
        .await
        .map_err(|err| McpOAuthError::Discovery(err.to_string()))
}

async fn protected_resource(endpoint: &Url) -> Option<ProtectedResourceMetadata> {
    let base = origin(endpoint);
    let path = endpoint.path().trim_end_matches('/');
    let mut candidates = Vec::new();
    if !path.is_empty() {
        candidates.push(format!("{base}/.well-known/oauth-protected-resource{path}"));
    }
    candidates.push(format!("{base}/.well-known/oauth-protected-resource"));
    for candidate in candidates {
        if let Ok(metadata) = get_json::<ProtectedResourceMetadata>(&candidate).await
            && !metadata.authorization_servers.is_empty()
        {
            return Some(metadata);
        }
    }
    None
}

async fn authorization_server(issuer: &str) -> Result<AuthorizationServerMetadata, McpOAuthError> {
    let trimmed = issuer.trim_end_matches('/');
    let candidates = [
        format!("{trimmed}/.well-known/oauth-authorization-server"),
        format!("{trimmed}/.well-known/openid-configuration"),
    ];
    let mut last_error = None;
    for candidate in candidates {
        match get_json::<AuthorizationServerMetadata>(&candidate).await {
            Ok(metadata) => return Ok(metadata),
            Err(err) => last_error = Some(err),
        }
    }
    Err(last_error.unwrap_or_else(|| {
        McpOAuthError::Discovery("no authorization server metadata found".to_owned())
    }))
}

/// Discovers OAuth metadata for an MCP endpoint and registers a public client
/// when the authorization server advertises dynamic registration.
pub async fn discover_and_register(
    mcp_endpoint: &str,
    redirect_uri: &str,
    configured_client_id: Option<&str>,
) -> Result<DiscoveredOAuth, McpOAuthError> {
    let endpoint = checked_url(mcp_endpoint)?;
    let resource = protected_resource(&endpoint).await;
    let issuer = resource
        .as_ref()
        .and_then(|metadata| metadata.authorization_servers.first())
        .cloned()
        .unwrap_or_else(|| origin(&endpoint));
    let metadata = authorization_server(&issuer).await?;
    if !metadata.code_challenge_methods_supported.is_empty()
        && !metadata
            .code_challenge_methods_supported
            .iter()
            .any(|method| method.eq_ignore_ascii_case("S256"))
    {
        return Err(McpOAuthError::Discovery(
            "authorization server does not support PKCE S256".to_owned(),
        ));
    }
    let scopes = resource
        .as_ref()
        .map(|metadata| metadata.scopes_supported.clone())
        .filter(|scopes| !scopes.is_empty())
        .unwrap_or_else(|| metadata.scopes_supported.clone());
    if let Some(client_id) = configured_client_id
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return Ok(DiscoveredOAuth {
            metadata,
            scopes,
            client_id: client_id.to_owned(),
            client_secret: None,
            token_endpoint_auth_method: None,
        });
    }
    let registration_endpoint = metadata.registration_endpoint.as_deref().ok_or_else(|| {
        McpOAuthError::Registration(
            "server does not advertise dynamic client registration; configure a client id"
                .to_owned(),
        )
    })?;
    let mut body = json!({
        "client_name": CLIENT_NAME,
        "redirect_uris": [redirect_uri],
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none",
    });
    if !scopes.is_empty() {
        body["scope"] = json!(scopes.join(" "));
    }
    let registration_url = checked_url(registration_endpoint)?;
    let response = client()
        .post(registration_url)
        .json(&body)
        .send()
        .await
        .map_err(|err| McpOAuthError::Transport(err.to_string()))?;
    if !response.status().is_success() {
        return Err(McpOAuthError::Registration(format!(
            "registration endpoint answered {}",
            response.status()
        )));
    }
    let registration: ClientRegistration = response
        .json()
        .await
        .map_err(|err| McpOAuthError::Registration(err.to_string()))?;
    Ok(DiscoveredOAuth {
        metadata,
        scopes,
        client_id: registration.client_id,
        client_secret: registration.client_secret,
        token_endpoint_auth_method: registration.token_endpoint_auth_method,
    })
}

/// Builds an authorization-code + PKCE authorization URL.
pub fn authorization_url(
    metadata: &AuthorizationServerMetadata,
    client_id: &str,
    redirect_uri: &str,
    state: &str,
    code_challenge: &str,
    scopes: &[String],
) -> Result<String, McpOAuthError> {
    let mut url = checked_url(&metadata.authorization_endpoint)?;
    {
        let mut query = url.query_pairs_mut();
        query.append_pair("response_type", "code");
        query.append_pair("client_id", client_id);
        query.append_pair("redirect_uri", redirect_uri);
        query.append_pair("state", state);
        query.append_pair("code_challenge", code_challenge);
        query.append_pair("code_challenge_method", "S256");
        if !scopes.is_empty() {
            query.append_pair("scope", &scopes.join(" "));
        }
    }
    Ok(url.to_string())
}

/// Computes the S256 PKCE challenge for a verifier.
pub fn pkce_challenge(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}

async fn token_request(
    metadata: &AuthorizationServerMetadata,
    client_id: &str,
    client_secret: Option<&str>,
    auth_method: Option<&str>,
    mut form: Vec<(String, String)>,
) -> Result<TokenResponse, McpOAuthError> {
    let token_url = checked_url(&metadata.token_endpoint)?;
    let mut request = client().post(token_url);
    if auth_method == Some("client_secret_basic")
        && let Some(secret) = client_secret
    {
        request = request.basic_auth(client_id, Some(secret));
    } else {
        form.push(("client_id".to_owned(), client_id.to_owned()));
        if let Some(secret) = client_secret {
            form.push(("client_secret".to_owned(), secret.to_owned()));
        }
    }
    let response = request
        .form(&form)
        .send()
        .await
        .map_err(|err| McpOAuthError::Transport(err.to_string()))?;
    if !response.status().is_success() {
        let body = response.text().await.unwrap_or_default();
        return Err(McpOAuthError::Token(body.chars().take(300).collect()));
    }
    response
        .json::<TokenResponse>()
        .await
        .map_err(|err| McpOAuthError::Token(err.to_string()))
}

/// Exchanges an authorization code for tokens using PKCE.
pub async fn exchange_code(
    metadata: &AuthorizationServerMetadata,
    client_id: &str,
    client_secret: Option<&str>,
    auth_method: Option<&str>,
    code: &str,
    redirect_uri: &str,
    code_verifier: &str,
) -> Result<TokenResponse, McpOAuthError> {
    token_request(
        metadata,
        client_id,
        client_secret,
        auth_method,
        vec![
            ("grant_type".to_owned(), "authorization_code".to_owned()),
            ("code".to_owned(), code.to_owned()),
            ("redirect_uri".to_owned(), redirect_uri.to_owned()),
            ("code_verifier".to_owned(), code_verifier.to_owned()),
        ],
    )
    .await
}

/// Refreshes an access token.
pub async fn refresh_access_token(
    metadata: &AuthorizationServerMetadata,
    client_id: &str,
    client_secret: Option<&str>,
    auth_method: Option<&str>,
    refresh_token: &str,
) -> Result<TokenResponse, McpOAuthError> {
    token_request(
        metadata,
        client_id,
        client_secret,
        auth_method,
        vec![
            ("grant_type".to_owned(), "refresh_token".to_owned()),
            ("refresh_token".to_owned(), refresh_token.to_owned()),
        ],
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_challenge_matches_rfc_7636_vector() {
        assert_eq!(
            pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn authorization_url_carries_pkce_and_scope() {
        let metadata: AuthorizationServerMetadata = serde_json::from_value(json!({
            "authorization_endpoint": "https://auth.example.invalid/authorize",
            "token_endpoint": "https://auth.example.invalid/token"
        }))
        .unwrap();
        let url = authorization_url(
            &metadata,
            "client-1",
            "https://api.lanting.example/mcp-servers/oauth/callback",
            "state-1",
            "challenge-1",
            &["read".to_owned(), "write".to_owned()],
        )
        .unwrap();
        let parsed = Url::parse(&url).unwrap();
        let pairs: std::collections::HashMap<_, _> = parsed.query_pairs().into_owned().collect();
        assert_eq!(pairs.get("response_type").map(String::as_str), Some("code"));
        assert_eq!(pairs.get("client_id").map(String::as_str), Some("client-1"));
        assert_eq!(
            pairs.get("code_challenge_method").map(String::as_str),
            Some("S256")
        );
        assert_eq!(pairs.get("scope").map(String::as_str), Some("read write"));
    }

    #[test]
    fn stored_oauth_roundtrips_and_reports_connected() {
        let stored = StoredOAuth {
            enabled: true,
            client_id: Some("client-1".to_owned()),
            access_token_ciphertext: Some("cipher".to_owned()),
            access_token_nonce: Some("nonce".to_owned()),
            ..StoredOAuth::default()
        };
        let parsed = StoredOAuth::from_value(&stored.to_value());
        assert_eq!(parsed, stored);
        assert!(parsed.connected());
        assert!(!StoredOAuth::default().connected());
    }

    #[test]
    fn token_projection_keeps_metadata_and_credentials_separate() {
        let stored = StoredOAuth {
            enabled: true,
            client_id: Some("client-1".to_owned()),
            token_endpoint: Some("https://auth.example.invalid/token".to_owned()),
            access_token_ciphertext: Some("access".to_owned()),
            access_token_nonce: Some("access-nonce".to_owned()),
            refresh_token_ciphertext: Some("refresh".to_owned()),
            refresh_token_nonce: Some("refresh-nonce".to_owned()),
            scope: Some("read".to_owned()),
            expires_at: Some(1_700_000_000),
            connected_at: Some(1_699_999_000),
            ..StoredOAuth::default()
        };

        let tokens = stored.tokens_only();
        assert!(!tokens.enabled);
        assert!(tokens.client_id.is_none());
        assert!(tokens.token_endpoint.is_none());
        assert!(tokens.connected());
        assert_eq!(tokens.scope.as_deref(), Some("read"));

        let mut metadata = stored.clone();
        metadata.clear_tokens();
        assert!(metadata.enabled);
        assert_eq!(metadata.client_id.as_deref(), Some("client-1"));
        assert!(!metadata.connected());

        metadata.copy_tokens_from(&tokens);
        assert!(metadata.connected());
        assert_eq!(
            metadata.refresh_token_nonce.as_deref(),
            Some("refresh-nonce")
        );
        assert_eq!(metadata.expires_at, Some(1_700_000_000));
    }
}
