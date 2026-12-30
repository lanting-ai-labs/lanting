//! Authentication for the lanting platform.
//!
//! # M0: dev bearer token mode
//!
//! M0 ships without an identity provider, so every request is authenticated
//! against a single shared development bearer token:
//!
//! * `LANTING_DEV_TOKEN` — the expected token (default `dev-token`);
//! * `LANTING_DEV_TENANT_ID`, `LANTING_DEV_SPACE_ID`, `LANTING_DEV_USER_ID` — the
//!   principal the token resolves to. When one of them is unset it is derived
//!   deterministically from the token, so the same token always maps to the
//!   same tenant/space/user across restarts;
//! * `LANTING_DEV_ROLE` — the role of that principal (default `owner`).
//!
//! A request carries `Authorization: Bearer <token>`; the token is compared in
//! constant time and, on success, the [`Principal`] is handed to the handlers
//! through the [`Auth`] extractor.
//!
//! # OIDC mode
//!
//! Set `LANTING_OIDC_ISSUER` and `LANTING_OIDC_AUDIENCE` to switch the gateway
//! from dev tokens to OIDC bearer JWTs. Tokens are verified against the
//! issuer's JWKS (fetched lazily and cached for five minutes), including
//! signature, `exp`, `iss` and `aud`. Access tokens provide `sub` and `email`;
//! multi-tenant deployments also provide `tenant_id` (single-tenant
//! deployments may use `LANTING_DEFAULT_TENANT_ID`). Space and role are always
//! resolved from database membership, never trusted from the token.

use std::env;
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use axum::Json;
use axum::extract::FromRequestParts;
use axum::http::StatusCode;
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use jsonwebtoken::jwk::{Jwk, JwkSet};
use jsonwebtoken::{DecodingKey, Validation, decode, decode_header};
use lanting_authz::Role;
use lanting_types::{SpaceId, TenantId, UserId};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub mod saml;

pub use saml::{
    PublicSamlConfig, SamlAssertion, SamlConfig, SamlLoginAction, SamlLoginStart, SamlRuntime,
    SamlSessionIdentity, SamlTokenResponse,
};

/// Environment variable holding the expected development bearer token.
pub const ENV_DEV_TOKEN: &str = "LANTING_DEV_TOKEN";
/// Environment variable holding the tenant the dev principal belongs to.
pub const ENV_DEV_TENANT_ID: &str = "LANTING_DEV_TENANT_ID";
/// Environment variable holding the space the dev principal belongs to.
pub const ENV_DEV_SPACE_ID: &str = "LANTING_DEV_SPACE_ID";
/// Environment variable holding the user id of the dev principal.
pub const ENV_DEV_USER_ID: &str = "LANTING_DEV_USER_ID";
/// Environment variable holding the role of the dev principal.
pub const ENV_DEV_ROLE: &str = "LANTING_DEV_ROLE";
/// Expected OIDC issuer (`iss`) claim; enables OIDC mode when paired with the audience.
pub const ENV_OIDC_ISSUER: &str = "LANTING_OIDC_ISSUER";
/// Expected OIDC audience (`aud`) claim.
pub const ENV_OIDC_AUDIENCE: &str = "LANTING_OIDC_AUDIENCE";
/// Optional explicit JWKS URL; otherwise `issuer/.well-known/openid-configuration` is used.
pub const ENV_OIDC_JWKS_URL: &str = "LANTING_OIDC_JWKS_URL";
/// OIDC public client identifier exposed to NSH clients.
pub const ENV_OIDC_CLIENT_ID: &str = "LANTING_OIDC_CLIENT_ID";
/// Inline IdP metadata XML for environment-configured SAML SSO.
pub const ENV_SAML_IDP_METADATA: &str = "LANTING_SAML_IDP_METADATA";
/// Path to an IdP metadata XML file for SAML SSO.
pub const ENV_SAML_IDP_METADATA_FILE: &str = "LANTING_SAML_IDP_METADATA_FILE";
/// SP entity id advertised to the SAML IdP.
pub const ENV_SAML_ENTITY_ID: &str = "LANTING_SAML_ENTITY_ID";
/// Assertion Consumer Service URL registered with the SAML IdP.
pub const ENV_SAML_ACS_URL: &str = "LANTING_SAML_ACS_URL";
/// Tenant assigned to SAML logins when no separate default is configured.
pub const ENV_SAML_DEFAULT_TENANT_ID: &str = "LANTING_SAML_DEFAULT_TENANT_ID";
/// HMAC secret used to sign Lanting SAML session tokens.
pub const ENV_SAML_SESSION_SECRET: &str = "LANTING_SAML_SESSION_SECRET";
/// SAML attribute carrying the verified email address.
pub const ENV_SAML_EMAIL_ATTRIBUTE: &str = "LANTING_SAML_EMAIL_ATTRIBUTE";
/// SAML attribute carrying the display name.
pub const ENV_SAML_DISPLAY_NAME_ATTRIBUTE: &str = "LANTING_SAML_DISPLAY_NAME_ATTRIBUTE";
/// Fallback tenant for single-tenant self-hosted deployments.
pub const ENV_DEFAULT_TENANT_ID: &str = "LANTING_DEFAULT_TENANT_ID";
/// Header selecting the active space for a request.
pub const SPACE_HEADER: &str = "x-lanting-space";
/// The placeholder token used when `LANTING_DEV_TOKEN` is unset. Not a secret.
pub const DEFAULT_DEV_TOKEN: &str = "dev-token";
/// The default role of the dev principal.
pub const DEFAULT_DEV_ROLE: Role = Role::Owner;
/// How long fetched JWKS are cached before a refresh.
pub const JWKS_CACHE_TTL: Duration = Duration::from_secs(300);

/// OIDC resource-server settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OidcConfig {
    /// Expected issuer.
    pub issuer: String,
    /// Expected audience.
    pub audience: String,
    /// Public OAuth/OIDC client id.
    pub client_id: String,
    /// Tenant used when access tokens do not carry a tenant claim.
    pub default_tenant_id: Option<TenantId>,
    /// Optional direct JWKS endpoint.
    pub jwks_url: Option<String>,
}

/// Non-secret OIDC settings safe to expose to the NSH client.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PublicOidcConfig {
    /// Issuer used for discovery.
    pub issuer: String,
    /// Public client id.
    pub client_id: String,
    /// Requested scopes.
    pub scopes: String,
}

/// The authenticated caller of a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Principal {
    /// Tenant the caller belongs to; every query runs inside this tenant.
    pub tenant_id: TenantId,
    /// Space the caller is acting in.
    pub space_id: SpaceId,
    /// The calling user.
    pub user_id: UserId,
    /// Role of the caller inside the tenant.
    pub role: Role,
}

/// Identity proven by the bearer token before workspace membership resolution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthenticatedIdentity {
    /// Tenant selected by the token or deployment default.
    pub tenant_id: TenantId,
    /// Local or deterministically derived user id.
    pub user_id: UserId,
    /// OIDC issuer, or `dev` for the development bearer token.
    pub issuer: String,
    /// Stable subject inside the issuer.
    pub subject: String,
    /// Email claim when present.
    pub email: Option<String>,
    /// Whether the identity provider marked the email address as verified.
    pub email_verified: bool,
    /// Display name claim when present.
    pub display_name: Option<String>,
    /// Whether this came from the development token.
    pub is_dev: bool,
}

/// Resolves the active workspace principal from an authenticated identity.
#[async_trait]
pub trait PrincipalResolver: Send + Sync {
    /// Loads the user's membership for `requested_space`, or chooses a default
    /// membership when the header is absent.
    async fn resolve(
        &self,
        identity: &AuthenticatedIdentity,
        requested_space: Option<SpaceId>,
    ) -> Result<Principal, AuthError>;
}

/// Prefix reserved for opaque service-account access tokens.
pub const SERVICE_ACCOUNT_TOKEN_PREFIX: &str = "lanting_sa_";
/// Prefix reserved for opaque password-login session tokens.
pub const SESSION_TOKEN_PREFIX: &str = "lanting_session_";

/// Whether self-hosted local password authentication is enabled.
///
/// A non-empty `LANTING_ADMIN_EMAIL` switches the deployment to local
/// administrator credentials and disables the development bearer token.
pub fn local_auth_enabled() -> bool {
    std::env::var("LANTING_ADMIN_EMAIL")
        .ok()
        .is_some_and(|value| !value.trim().is_empty())
}

/// Resolves an opaque service-account token into a workspace principal.
#[async_trait]
pub trait AccessTokenResolver: Send + Sync {
    /// Returns `None` when the token is unknown, expired, revoked or disabled.
    async fn resolve(
        &self,
        token: &str,
        requested_space: Option<SpaceId>,
    ) -> Result<Option<Principal>, AuthError>;

    /// Resolves the identity behind a session token for `/me` and onboarding.
    async fn identity(&self, _token: &str) -> Result<Option<AuthenticatedIdentity>, AuthError> {
        Ok(None)
    }
}

/// Records which dev identifiers were derived instead of read from the
/// environment, so the startup log can say so.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GeneratedIds {
    /// `LANTING_DEV_TENANT_ID` was derived from the token.
    pub tenant_id: bool,
    /// `LANTING_DEV_SPACE_ID` was derived from the token.
    pub space_id: bool,
    /// `LANTING_DEV_USER_ID` was derived from the token.
    pub user_id: bool,
}

impl GeneratedIds {
    /// Whether any identifier was derived from the token.
    pub const fn any(&self) -> bool {
        self.tenant_id || self.space_id || self.user_id
    }
}

/// The dev mode authentication configuration.
///
/// `Debug` is implemented by hand so the token can never leak into a log line.
#[derive(Clone, PartialEq, Eq)]
pub struct AuthConfig {
    /// Expected bearer token.
    pub token: String,
    /// Tenant the dev principal belongs to.
    pub tenant_id: TenantId,
    /// Space the dev principal belongs to.
    pub space_id: SpaceId,
    /// User id of the dev principal.
    pub user_id: UserId,
    /// Role of the dev principal.
    pub role: Role,
    /// Which identifiers were derived from the token.
    pub generated: GeneratedIds,
    /// OIDC settings; `Some` switches authentication from dev tokens to JWTs.
    pub oidc: Option<OidcConfig>,
    /// SAML Service Provider settings; `Some` enables SAML SSO.
    pub saml: Option<SamlConfig>,
}

impl fmt::Debug for AuthConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthConfig")
            .field("token", &"<redacted>")
            .field("tenant_id", &self.tenant_id)
            .field("space_id", &self.space_id)
            .field("user_id", &self.user_id)
            .field("role", &self.role)
            .field("generated", &self.generated)
            .field("oidc", &self.oidc)
            .field("saml", &self.saml)
            .finish()
    }
}

impl AuthConfig {
    /// Reads the dev authentication configuration from the environment.
    pub fn from_env() -> Self {
        Self::from_lookup(|key| env::var(key).ok())
    }

    /// Shared implementation so tests can inject a fake environment.
    fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Self {
        let var = |key: &str| lookup(key).filter(|value| !value.is_empty());

        let token = var(ENV_DEV_TOKEN).unwrap_or_else(|| DEFAULT_DEV_TOKEN.to_owned());

        let (tenant_id, generated_tenant) = resolve_uuid(
            var(ENV_DEV_TENANT_ID).as_deref(),
            &token,
            "tenant",
            ENV_DEV_TENANT_ID,
        );
        let (space_id, generated_space) = resolve_uuid(
            var(ENV_DEV_SPACE_ID).as_deref(),
            &token,
            "space",
            ENV_DEV_SPACE_ID,
        );
        let (user_id, generated_user) = resolve_uuid(
            var(ENV_DEV_USER_ID).as_deref(),
            &token,
            "user",
            ENV_DEV_USER_ID,
        );

        let role = match var(ENV_DEV_ROLE) {
            Some(value) => match value.parse::<Role>() {
                Ok(role) => role,
                Err(_) => {
                    tracing::warn!(
                        value = %value,
                        default = %DEFAULT_DEV_ROLE,
                        "ignoring unrecognised dev role, falling back to the default"
                    );
                    DEFAULT_DEV_ROLE
                }
            },
            None => DEFAULT_DEV_ROLE,
        };

        let oidc_issuer = var(ENV_OIDC_ISSUER);
        let oidc_audience = var(ENV_OIDC_AUDIENCE);
        let oidc_client_id = var(ENV_OIDC_CLIENT_ID).unwrap_or_else(|| "lanting-client".to_owned());
        let default_tenant_id =
            var(ENV_DEFAULT_TENANT_ID).and_then(|raw| match Uuid::parse_str(&raw) {
                Ok(id) => Some(TenantId::new(id)),
                Err(_) => {
                    tracing::warn!(
                        value = %raw,
                        "ignoring LANTING_DEFAULT_TENANT_ID: it is not a UUID"
                    );
                    None
                }
            });
        let oidc = match (oidc_issuer, oidc_audience) {
            (Some(issuer), Some(audience)) => Some(OidcConfig {
                issuer,
                audience,
                client_id: oidc_client_id,
                default_tenant_id,
                jwks_url: var(ENV_OIDC_JWKS_URL),
            }),
            (None, None) => None,
            _ => {
                tracing::warn!(
                    "both LANTING_OIDC_ISSUER and LANTING_OIDC_AUDIENCE are required; keeping dev authentication"
                );
                None
            }
        };

        let saml_metadata = var(ENV_SAML_IDP_METADATA).or_else(|| {
            var(ENV_SAML_IDP_METADATA_FILE).and_then(|path| match std::fs::read_to_string(&path) {
                Ok(xml) => Some(xml),
                Err(error) => {
                    tracing::warn!(path = %path, error = %error, "could not read SAML IdP metadata file");
                    None
                }
            })
        });
        let saml_entity_id = var(ENV_SAML_ENTITY_ID);
        let saml_acs_url = var(ENV_SAML_ACS_URL);
        let saml_tenant = var(ENV_SAML_DEFAULT_TENANT_ID)
            .and_then(|raw| Uuid::parse_str(&raw).ok())
            .map(TenantId::new)
            .or(default_tenant_id);
        let saml_secret = var(ENV_SAML_SESSION_SECRET);
        let saml_email_attribute =
            var(ENV_SAML_EMAIL_ATTRIBUTE).unwrap_or_else(|| "email".to_owned());
        let saml_display_name_attribute =
            var(ENV_SAML_DISPLAY_NAME_ATTRIBUTE).unwrap_or_else(|| "displayName".to_owned());
        let saml = match (
            saml_metadata,
            saml_entity_id,
            saml_acs_url,
            saml_tenant,
            saml_secret,
        ) {
            (Some(metadata), Some(entity_id), Some(acs_url), Some(tenant_id), Some(secret)) => {
                match SamlConfig::new(
                    entity_id,
                    acs_url,
                    tenant_id,
                    saml_email_attribute,
                    saml_display_name_attribute,
                    metadata,
                    secret,
                ) {
                    Ok(config) => Some(config),
                    Err(error) => {
                        tracing::warn!(%error, "SAML SSO disabled");
                        None
                    }
                }
            }
            (None, None, None, _, None) => None,
            _ => {
                tracing::warn!(
                    "SAML SSO requires IdP metadata, LANTING_SAML_ENTITY_ID, LANTING_SAML_ACS_URL, a default tenant and LANTING_SAML_SESSION_SECRET"
                );
                None
            }
        };

        Self {
            token,
            tenant_id: TenantId::new(tenant_id),
            space_id: SpaceId::new(space_id),
            user_id: UserId::new(user_id),
            role,
            generated: GeneratedIds {
                tenant_id: generated_tenant,
                space_id: generated_space,
                user_id: generated_user,
            },
            oidc,
            saml,
        }
    }

    /// The principal this configuration resolves the dev token to.
    pub const fn principal(&self) -> Principal {
        Principal {
            tenant_id: self.tenant_id,
            space_id: self.space_id,
            user_id: self.user_id,
            role: self.role,
        }
    }

    /// Returns non-secret OIDC settings for the NSH client.
    pub fn public_oidc(&self) -> Option<PublicOidcConfig> {
        self.oidc.as_ref().map(|oidc| PublicOidcConfig {
            issuer: oidc.issuer.clone(),
            client_id: oidc.client_id.clone(),
            scopes: "openid profile email offline_access".to_owned(),
        })
    }

    /// Returns non-secret SAML settings for the NSH client.
    pub fn public_saml(&self) -> Option<PublicSamlConfig> {
        self.saml.as_ref().map(|_| PublicSamlConfig {
            login_path: "/auth/saml/login".to_owned(),
            exchange_path: "/auth/saml/exchange".to_owned(),
            metadata_path: "/auth/saml/metadata".to_owned(),
        })
    }

    /// Emits the single startup log line describing the dev principal.
    ///
    /// The identifiers are logged so a developer can point a client at the
    /// right tenant; the token is never logged.
    pub fn log_startup(&self) {
        if let Some(oidc) = &self.oidc {
            tracing::info!(
                issuer = %oidc.issuer,
                audience = %oidc.audience,
                "OIDC authentication enabled"
            );
        }
        if let Some(saml) = &self.saml {
            tracing::info!(
                entity_id = %saml.entity_id,
                acs_url = %saml.acs_url,
                tenant_id = %saml.default_tenant_id,
                "SAML authentication enabled"
            );
        }
        if self.oidc.is_none() && self.saml.is_none() {
            tracing::info!(
                tenant_id = %self.tenant_id,
                space_id = %self.space_id,
                user_id = %self.user_id,
                role = %self.role,
                generated = self.generated.any(),
                "dev authentication principal"
            );
        }
    }
}

/// Resolves one dev identifier: the configured UUID when it parses, otherwise a
/// UUID derived deterministically from the dev token.
fn resolve_uuid(value: Option<&str>, token: &str, label: &str, env_name: &str) -> (Uuid, bool) {
    if let Some(raw) = value {
        match Uuid::parse_str(raw) {
            Ok(id) => return (id, false),
            Err(_) => {
                tracing::warn!(
                    env = env_name,
                    "ignoring {env_name}: it is not a UUID, deriving one from the dev token instead"
                );
            }
        }
    }

    (derive_uuid(token, label), true)
}

/// Derives a stable UUID from the dev token and a label.
///
/// Deriving instead of generating a random UUID keeps the dev principal
/// identical across restarts of the same token, which is what a client needs
/// so its sessions survive a gateway restart.
fn derive_uuid(token: &str, label: &str) -> Uuid {
    let mut hasher = Sha256::new();
    hasher.update(b"lanting-dev-identity:");
    hasher.update(label.as_bytes());
    hasher.update(b":");
    hasher.update(token.as_bytes());
    let digest = hasher.finalize();

    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    // Shape the bytes like an RFC 4122 version 4 UUID so tooling that checks
    // the version nibble stays happy.
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Uuid::from_bytes(bytes)
}

/// Compares two byte strings without short circuiting on the first mismatch.
fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right) {
        diff |= a ^ b;
    }
    diff == 0
}

/// Extracts the token from an `Authorization` header value.
fn bearer_token(header: &str) -> Option<&str> {
    let (scheme, token) = header.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    let token = token.trim();
    if token.is_empty() { None } else { Some(token) }
}

/// Why a request was not authenticated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthError {
    /// No `Authorization: Bearer …` header was sent.
    MissingToken,
    /// The bearer token did not match.
    InvalidToken,
    /// The router was built without an [`AuthState`] extension.
    Misconfigured,
    /// The OIDC provider or its JWKS endpoint could not be reached or parsed.
    ProviderUnavailable,
    /// The authenticated user has no active membership.
    MembershipRequired,
    /// The requested workspace is not available to the caller.
    Forbidden,
    /// The user must change the initial password before continuing.
    PasswordChangeRequired,
    /// The user must complete the first-login workspace setup.
    SetupRequired,
}

impl fmt::Display for AuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingToken => f.write_str("missing bearer token"),
            Self::InvalidToken => f.write_str("invalid bearer token"),
            Self::Misconfigured => f.write_str("authentication is not configured"),
            Self::ProviderUnavailable => f.write_str("OIDC provider is unavailable"),
            Self::MembershipRequired => f.write_str("workspace membership is required"),
            Self::Forbidden => f.write_str("workspace access is forbidden"),
            Self::PasswordChangeRequired => {
                f.write_str("password change is required before continuing")
            }
            Self::SetupRequired => f.write_str("workspace setup is required before continuing"),
        }
    }
}

impl std::error::Error for AuthError {}

impl IntoResponse for AuthError {
    fn into_response(self) -> Response {
        let code = match self {
            Self::MissingToken | Self::InvalidToken => "unauthorized",
            Self::Misconfigured => "internal_error",
            Self::ProviderUnavailable => "auth_unavailable",
            Self::MembershipRequired => "membership_required",
            Self::Forbidden => "forbidden",
            Self::PasswordChangeRequired => "password_change_required",
            Self::SetupRequired => "setup_required",
        };
        let status = match self {
            Self::MissingToken | Self::InvalidToken => StatusCode::UNAUTHORIZED,
            Self::Misconfigured => StatusCode::INTERNAL_SERVER_ERROR,
            Self::ProviderUnavailable => StatusCode::SERVICE_UNAVAILABLE,
            Self::MembershipRequired | Self::Forbidden => StatusCode::FORBIDDEN,
            Self::PasswordChangeRequired => StatusCode::FORBIDDEN,
            Self::SetupRequired => StatusCode::FORBIDDEN,
        };
        (
            status,
            Json(json!({ "code": code, "message": self.to_string() })),
        )
            .into_response()
    }
}

/// Shared authentication state, inserted into the request extensions by the
/// gateway.
#[derive(Clone)]
pub struct AuthState {
    config: Arc<AuthConfig>,
    http: reqwest::Client,
    jwks: Arc<Mutex<Option<CachedJwks>>>,
    resolver: Option<Arc<dyn PrincipalResolver>>,
    access_tokens: Option<Arc<dyn AccessTokenResolver>>,
    saml: Option<SamlRuntime>,
    saml_error: Option<String>,
}

#[derive(Clone)]
struct CachedJwks {
    fetched_at: Instant,
    set: JwkSet,
}

#[derive(Debug, Deserialize)]
struct OidcDiscovery {
    jwks_uri: String,
}

#[derive(Debug, Deserialize)]
struct OidcClaims {
    sub: String,
    #[serde(default)]
    tenant_id: Option<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    email_verified: bool,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    user_id: Option<String>,
}

impl AuthState {
    /// Wraps an [`AuthConfig`].
    pub fn new(config: AuthConfig) -> Self {
        let (saml, saml_error) = match config.saml.clone() {
            Some(saml) => match SamlRuntime::new(saml) {
                Ok(runtime) => (Some(runtime), None),
                Err(error) => {
                    tracing::warn!(%error, "SAML SSO runtime could not be initialized");
                    (None, Some(error))
                }
            },
            None => (None, None),
        };
        Self {
            config: Arc::new(config),
            http: reqwest::Client::new(),
            jwks: Arc::new(Mutex::new(None)),
            resolver: None,
            access_tokens: None,
            saml,
            saml_error,
        }
    }

    /// Installs the database-backed membership resolver.
    pub fn with_principal_resolver(mut self, resolver: Arc<dyn PrincipalResolver>) -> Self {
        self.resolver = Some(resolver);
        self
    }

    /// Installs the database-backed opaque access-token resolver.
    pub fn with_access_token_resolver(mut self, resolver: Arc<dyn AccessTokenResolver>) -> Self {
        self.access_tokens = Some(resolver);
        self
    }

    /// The wrapped configuration.
    pub fn config(&self) -> &AuthConfig {
        &self.config
    }

    /// The principal the dev token resolves to.
    pub fn principal(&self) -> Principal {
        self.config.principal()
    }

    /// Returns non-secret OIDC configuration for clients.
    pub fn public_oidc(&self) -> Option<PublicOidcConfig> {
        self.config.public_oidc()
    }

    /// Returns non-secret SAML settings when the runtime is ready.
    pub fn public_saml(&self) -> Option<PublicSamlConfig> {
        self.saml.as_ref().map(|_| PublicSamlConfig {
            login_path: "/auth/saml/login".to_owned(),
            exchange_path: "/auth/saml/exchange".to_owned(),
            metadata_path: "/auth/saml/metadata".to_owned(),
        })
    }

    /// Returns the initialized SAML runtime, or a configuration error.
    pub fn saml_runtime(&self) -> Result<&SamlRuntime, AuthError> {
        self.saml.as_ref().ok_or_else(|| {
            if self.saml_error.is_some() {
                AuthError::Misconfigured
            } else {
                AuthError::ProviderUnavailable
            }
        })
    }

    /// Turns an `Authorization` header value into a [`Principal`].
    pub async fn authenticate(&self, authorization: Option<&str>) -> Result<Principal, AuthError> {
        self.authenticate_with_space(authorization, None).await
    }

    /// Authenticates and resolves the requested workspace membership.
    pub async fn authenticate_with_space(
        &self,
        authorization: Option<&str>,
        requested_space: Option<SpaceId>,
    ) -> Result<Principal, AuthError> {
        let header = authorization.ok_or(AuthError::MissingToken)?;
        let token = bearer_token(header).ok_or(AuthError::MissingToken)?;
        if token.starts_with(SERVICE_ACCOUNT_TOKEN_PREFIX)
            || token.starts_with(SESSION_TOKEN_PREFIX)
        {
            let resolver = self.access_tokens.as_ref().ok_or(AuthError::InvalidToken)?;
            return resolver
                .resolve(token, requested_space)
                .await?
                .ok_or(AuthError::InvalidToken);
        }
        let identity = self.identity(authorization).await?;
        if identity.is_dev {
            return Ok(self.principal());
        }
        let resolver = self.resolver.as_ref().ok_or(AuthError::Misconfigured)?;
        resolver.resolve(&identity, requested_space).await
    }

    /// Validates the token and returns the proven identity without resolving
    /// workspace membership.
    pub async fn identity(
        &self,
        authorization: Option<&str>,
    ) -> Result<AuthenticatedIdentity, AuthError> {
        let header = authorization.ok_or(AuthError::MissingToken)?;
        let token = bearer_token(header).ok_or(AuthError::MissingToken)?;

        if token.starts_with(SESSION_TOKEN_PREFIX) {
            let resolver = self.access_tokens.as_ref().ok_or(AuthError::InvalidToken)?;
            return resolver
                .identity(token)
                .await?
                .ok_or(AuthError::InvalidToken);
        }

        if let Some(saml) = &self.saml
            && let Ok(identity) = saml.authenticate_session(token)
        {
            return Ok(identity);
        }

        if let Some(oidc) = &self.config.oidc {
            return self.authenticate_oidc_identity(token, oidc).await;
        }

        if self.config.saml.is_some() {
            return Err(AuthError::InvalidToken);
        }

        if local_auth_enabled() {
            return Err(AuthError::InvalidToken);
        }

        if constant_time_eq(token.as_bytes(), self.config.token.as_bytes()) {
            let principal = self.principal();
            Ok(AuthenticatedIdentity {
                tenant_id: principal.tenant_id,
                user_id: principal.user_id,
                issuer: "dev".to_owned(),
                subject: principal.user_id.to_string(),
                email: None,
                email_verified: false,
                display_name: None,
                is_dev: true,
            })
        } else {
            Err(AuthError::InvalidToken)
        }
    }

    async fn authenticate_oidc_identity(
        &self,
        token: &str,
        oidc: &OidcConfig,
    ) -> Result<AuthenticatedIdentity, AuthError> {
        let header = decode_header(token).map_err(|_| AuthError::InvalidToken)?;

        let mut set = self.jwks(oidc, false).await?;
        let mut jwk = find_jwk(&set, &header);
        if jwk.is_none() {
            set = self.jwks(oidc, true).await?;
            jwk = find_jwk(&set, &header);
        }
        let jwk = jwk.ok_or(AuthError::InvalidToken)?;
        let key = DecodingKey::from_jwk(jwk).map_err(|_| AuthError::InvalidToken)?;

        let mut validation = Validation::new(header.alg);
        validation.leeway = 60;
        validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
        validation.set_audience(&[oidc.audience.as_str()]);
        validation.set_issuer(&[oidc.issuer.as_str()]);

        let claims = decode::<OidcClaims>(token, &key, &validation)
            .map_err(|_| AuthError::InvalidToken)?
            .claims;
        let tenant_id = match claims.tenant_id.as_deref() {
            Some(raw) => TenantId::new(Uuid::parse_str(raw).map_err(|_| AuthError::InvalidToken)?),
            None => oidc.default_tenant_id.ok_or(AuthError::InvalidToken)?,
        };
        let user_id = match claims.user_id.as_deref() {
            Some(raw) => Uuid::parse_str(raw).map_err(|_| AuthError::InvalidToken)?,
            None => derive_uuid(&claims.sub, "oidc-user"),
        };

        Ok(AuthenticatedIdentity {
            tenant_id,
            user_id: UserId::new(user_id),
            issuer: oidc.issuer.clone(),
            subject: claims.sub,
            email: claims.email.map(|email| email.trim().to_ascii_lowercase()),
            email_verified: claims.email_verified,
            display_name: claims.name,
            is_dev: false,
        })
    }

    async fn jwks(&self, oidc: &OidcConfig, force_refresh: bool) -> Result<JwkSet, AuthError> {
        if !force_refresh
            && let Ok(cache) = self.jwks.lock()
            && let Some(cached) = cache.as_ref()
            && cached.fetched_at.elapsed() < JWKS_CACHE_TTL
        {
            return Ok(cached.set.clone());
        }

        let jwks_url = match &oidc.jwks_url {
            Some(url) => url.clone(),
            None => {
                let discovery_url = format!(
                    "{}/.well-known/openid-configuration",
                    oidc.issuer.trim_end_matches('/')
                );
                let discovery = self
                    .http
                    .get(discovery_url)
                    .send()
                    .await
                    .and_then(reqwest::Response::error_for_status)
                    .map_err(|_| AuthError::ProviderUnavailable)?
                    .json::<OidcDiscovery>()
                    .await
                    .map_err(|_| AuthError::ProviderUnavailable)?;
                discovery.jwks_uri
            }
        };

        let set = self
            .http
            .get(jwks_url)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|_| AuthError::ProviderUnavailable)?
            .json::<JwkSet>()
            .await
            .map_err(|_| AuthError::ProviderUnavailable)?;

        if let Ok(mut cache) = self.jwks.lock() {
            *cache = Some(CachedJwks {
                fetched_at: Instant::now(),
                set: set.clone(),
            });
        }
        Ok(set)
    }
}

fn find_jwk<'a>(set: &'a JwkSet, header: &jsonwebtoken::Header) -> Option<&'a Jwk> {
    if let Some(kid) = &header.kid {
        return set
            .keys
            .iter()
            .find(|jwk| jwk.common.key_id.as_deref() == Some(kid.as_str()));
    }
    (set.keys.len() == 1).then(|| &set.keys[0])
}

/// The authenticated caller of a request.
///
/// Handlers take `Auth(principal): Auth` as an argument; the extractor reads
/// the [`AuthState`] the gateway installed in the request extensions and turns
/// the `Authorization` header into a [`Principal`]. The principal is also
/// inserted into the request extensions, so a middleware or a handler that
/// does not take the extractor can read it with
/// `parts.extensions.get::<Principal>()`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Auth(pub Principal);

impl<S> FromRequestParts<S> for Auth
where
    S: Send + Sync,
{
    type Rejection = AuthError;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        if let Some(principal) = parts.extensions.get::<Principal>().copied() {
            return Ok(Auth(principal));
        }
        let state = parts
            .extensions
            .get::<AuthState>()
            .cloned()
            .ok_or(AuthError::Misconfigured)?;
        let header = parts
            .headers
            .get(AUTHORIZATION)
            .and_then(|value| value.to_str().ok());
        let requested_space = match parts
            .headers
            .get(SPACE_HEADER)
            .and_then(|value| value.to_str().ok())
        {
            Some(value) => Some(
                value
                    .trim()
                    .parse::<SpaceId>()
                    .map_err(|_| AuthError::Forbidden)?,
            ),
            None => None,
        };

        let principal = state
            .authenticate_with_space(header, requested_space)
            .await?;
        parts.extensions.insert(principal);

        Ok(Auth(principal))
    }
}

/// Authenticated identity without workspace membership resolution.
#[derive(Clone, Debug)]
pub struct IdentityAuth(pub AuthenticatedIdentity);

impl<S> FromRequestParts<S> for IdentityAuth
where
    S: Send + Sync,
{
    type Rejection = AuthError;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        if let Some(identity) = parts.extensions.get::<AuthenticatedIdentity>().cloned() {
            return Ok(IdentityAuth(identity));
        }
        let state = parts
            .extensions
            .get::<AuthState>()
            .cloned()
            .ok_or(AuthError::Misconfigured)?;
        let header = parts
            .headers
            .get(AUTHORIZATION)
            .and_then(|value| value.to_str().ok());
        let identity = state.identity(header).await?;
        parts.extensions.insert(identity.clone());
        Ok(IdentityAuth(identity))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup_from(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let pairs: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |key: &str| pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
    }

    async fn serve_jwks(body: serde_json::Value) -> (String, tokio::task::JoinHandle<()>) {
        use axum::routing::get;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let app = axum::Router::new().route(
            "/jwks",
            get(move || {
                let body = body.clone();
                async move { Json(body) }
            }),
        );
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://{address}"), task)
    }

    #[test]
    fn defaults_use_the_placeholder_token_and_derived_ids() {
        let config = AuthConfig::from_lookup(|_| None);

        assert_eq!(config.token, DEFAULT_DEV_TOKEN);
        assert_eq!(config.role, Role::Owner);
        assert!(config.generated.any());
        assert!(config.generated.tenant_id);
        assert!(config.generated.space_id);
        assert!(config.generated.user_id);
        assert!(config.oidc.is_none());
    }

    #[test]
    fn derived_ids_are_stable_for_the_same_token() {
        let first = AuthConfig::from_lookup(|_| None);
        let second = AuthConfig::from_lookup(|_| None);

        assert_eq!(first.tenant_id, second.tenant_id);
        assert_eq!(first.space_id, second.space_id);
        assert_eq!(first.user_id, second.user_id);
        // The three derived ids must not collide with each other.
        assert_ne!(first.tenant_id.into_inner(), first.space_id.into_inner());
        assert_ne!(first.space_id.into_inner(), first.user_id.into_inner());
        assert_ne!(first.tenant_id.into_inner(), first.user_id.into_inner());
    }

    #[test]
    fn a_different_token_derives_different_ids() {
        let a = AuthConfig::from_lookup(lookup_from(&[(ENV_DEV_TOKEN, "dev-token")]));
        let b = AuthConfig::from_lookup(lookup_from(&[(ENV_DEV_TOKEN, "another-token")]));

        assert_ne!(a.tenant_id, b.tenant_id);
        assert_ne!(a.space_id, b.space_id);
        assert_ne!(a.user_id, b.user_id);
    }

    #[test]
    fn environment_ids_are_used_verbatim() {
        let tenant = "00000000-0000-0000-0000-0000000000a1";
        let space = "00000000-0000-0000-0000-0000000000b2";
        let user = "00000000-0000-0000-0000-0000000000c3";
        let config = AuthConfig::from_lookup(lookup_from(&[
            (ENV_DEV_TOKEN, "dev-token"),
            (ENV_DEV_TENANT_ID, tenant),
            (ENV_DEV_SPACE_ID, space),
            (ENV_DEV_USER_ID, user),
            (ENV_DEV_ROLE, "viewer"),
            (ENV_OIDC_ISSUER, "https://idp.example.invalid"),
            (ENV_OIDC_AUDIENCE, "lanting"),
            (ENV_OIDC_JWKS_URL, "https://idp.example.invalid/keys"),
        ]));

        assert_eq!(config.tenant_id.to_string(), tenant);
        assert_eq!(config.space_id.to_string(), space);
        assert_eq!(config.user_id.to_string(), user);
        assert_eq!(config.role, Role::Viewer);
        assert!(!config.generated.any());
        assert_eq!(
            config.oidc,
            Some(OidcConfig {
                issuer: "https://idp.example.invalid".to_owned(),
                audience: "lanting".to_owned(),
                client_id: "lanting-client".to_owned(),
                default_tenant_id: None,
                jwks_url: Some("https://idp.example.invalid/keys".to_owned()),
            })
        );
    }

    #[test]
    fn invalid_environment_ids_fall_back_to_derived_ones() {
        let config = AuthConfig::from_lookup(lookup_from(&[(ENV_DEV_TENANT_ID, "not-a-uuid")]));
        let derived = AuthConfig::from_lookup(|_| None);

        assert_eq!(config.tenant_id, derived.tenant_id);
        assert!(config.generated.tenant_id);
    }

    #[test]
    fn unknown_roles_fall_back_to_the_default() {
        let config = AuthConfig::from_lookup(lookup_from(&[(ENV_DEV_ROLE, "superuser")]));
        assert_eq!(config.role, DEFAULT_DEV_ROLE);
    }

    #[test]
    fn debug_output_redacts_the_token() {
        let config = AuthConfig::from_lookup(lookup_from(&[(ENV_DEV_TOKEN, "dev-token")]));
        let rendered = format!("{config:?}");
        assert!(rendered.contains("<redacted>"));
        assert!(!rendered.contains("dev-token"));
    }

    #[tokio::test]
    async fn the_dev_token_authenticates_and_other_tokens_do_not() {
        let state = AuthState::new(AuthConfig::from_lookup(|_| None));

        let principal = state
            .authenticate(Some("Bearer dev-token"))
            .await
            .expect("the default dev token authenticates");
        assert_eq!(principal, state.principal());

        // The scheme is matched case insensitively.
        assert!(state.authenticate(Some("bearer dev-token")).await.is_ok());

        assert_eq!(
            state.authenticate(Some("Bearer wrong-token")).await,
            Err(AuthError::InvalidToken)
        );
        assert_eq!(
            state.authenticate(Some("dev-token")).await,
            Err(AuthError::MissingToken)
        );
        assert_eq!(state.authenticate(None).await, Err(AuthError::MissingToken));
        assert_eq!(
            state.authenticate(Some("Bearer ")).await,
            Err(AuthError::MissingToken)
        );
    }

    #[test]
    fn constant_time_eq_compares_bytes() {
        assert!(constant_time_eq(b"dev-token", b"dev-token"));
        assert!(!constant_time_eq(b"dev-token", b"dev-tokeN"));
        assert!(!constant_time_eq(b"dev-token", b"dev"));
        assert!(constant_time_eq(b"", b""));
    }

    #[test]
    fn bearer_token_extraction() {
        assert_eq!(bearer_token("Bearer dev-token"), Some("dev-token"));
        assert_eq!(bearer_token("BEARER dev-token"), Some("dev-token"));
        assert_eq!(bearer_token("Basic abc"), None);
        assert_eq!(bearer_token("Bearer"), None);
        assert_eq!(bearer_token("Bearer   "), None);
    }

    #[tokio::test]
    async fn the_extractor_authenticates_and_publishes_the_principal() {
        use axum::http::Request;

        let config = AuthConfig::from_lookup(|_| None);
        let state = AuthState::new(config.clone());

        let request = Request::builder()
            .header(AUTHORIZATION, "Bearer dev-token")
            .extension(state)
            .body(())
            .unwrap();
        let (mut parts, _) = request.into_parts();

        let Auth(principal) = Auth::from_request_parts(&mut parts, &())
            .await
            .expect("the dev token authenticates");
        assert_eq!(principal, config.principal());
        assert_eq!(
            parts.extensions.get::<Principal>(),
            Some(&config.principal())
        );
    }

    #[tokio::test]
    async fn the_extractor_rejects_a_request_without_a_valid_token() {
        use axum::http::Request;

        let state = AuthState::new(AuthConfig::from_lookup(|_| None));
        let request = Request::builder()
            .header(AUTHORIZATION, "Bearer nope")
            .extension(state)
            .body(())
            .unwrap();
        let (mut parts, _) = request.into_parts();

        let rejection = Auth::from_request_parts(&mut parts, &())
            .await
            .expect_err("a wrong token is rejected");
        assert_eq!(rejection, AuthError::InvalidToken);
        assert!(parts.extensions.get::<Principal>().is_none());
    }

    #[test]
    fn auth_errors_render_401() {
        let response = AuthError::InvalidToken.into_response();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let response = AuthError::MissingToken.into_response();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let response = AuthError::ProviderUnavailable.into_response();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let response = AuthError::MembershipRequired.into_response();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    struct TestResolver {
        space_id: SpaceId,
    }

    struct TestAccessTokenResolver {
        requested_space: SpaceId,
    }

    #[async_trait]
    impl AccessTokenResolver for TestAccessTokenResolver {
        async fn resolve(
            &self,
            token: &str,
            requested_space: Option<SpaceId>,
        ) -> Result<Option<Principal>, AuthError> {
            if token != "lanting_sa_test-token" {
                return Ok(None);
            }
            Ok(Some(Principal {
                tenant_id: TenantId::new(Uuid::from_u128(0xa1)),
                space_id: requested_space.unwrap_or(self.requested_space),
                user_id: UserId::new(Uuid::from_u128(0xc3)),
                role: Role::Member,
            }))
        }
    }

    #[tokio::test]
    async fn service_account_tokens_use_the_opaque_resolver_and_requested_space() {
        let fallback = SpaceId::new(Uuid::from_u128(0xb2));
        let requested = SpaceId::new(Uuid::from_u128(0xb3));
        let state = AuthState::new(AuthConfig::from_lookup(|_| None)).with_access_token_resolver(
            Arc::new(TestAccessTokenResolver {
                requested_space: fallback,
            }),
        );
        let principal = state
            .authenticate_with_space(Some("Bearer lanting_sa_test-token"), Some(requested))
            .await
            .expect("service account token");
        assert_eq!(principal.space_id, requested);
        assert_eq!(principal.role, Role::Member);
        assert_eq!(
            state
                .authenticate(Some("Bearer lanting_sa_unknown"))
                .await
                .unwrap_err(),
            AuthError::InvalidToken
        );
    }

    #[async_trait]
    impl PrincipalResolver for TestResolver {
        async fn resolve(
            &self,
            identity: &AuthenticatedIdentity,
            requested_space: Option<SpaceId>,
        ) -> Result<Principal, AuthError> {
            Ok(Principal {
                tenant_id: identity.tenant_id,
                space_id: requested_space.unwrap_or(self.space_id),
                user_id: identity.user_id,
                role: Role::Member,
            })
        }
    }

    #[tokio::test]
    async fn oidc_tokens_are_verified_against_cached_jwks() {
        use base64::Engine;
        use base64::engine::general_purpose::URL_SAFE_NO_PAD;
        use chrono::Utc;
        use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
        use serde_json::json;

        let secret = b"lanting-oidc-test-secret-32-bytes";
        let jwks = json!({
            "keys": [{
                "kty": "oct",
                "kid": "test-key",
                "use": "sig",
                "alg": "HS256",
                "k": URL_SAFE_NO_PAD.encode(secret)
            }]
        });
        let (base_url, server) = serve_jwks(jwks).await;

        let config = AuthConfig {
            oidc: Some(OidcConfig {
                issuer: "https://idp.example.invalid".to_owned(),
                audience: "lanting".to_owned(),
                client_id: "lanting-client".to_owned(),
                default_tenant_id: None,
                jwks_url: Some(format!("{base_url}/jwks")),
            }),
            ..AuthConfig::from_lookup(|_| None)
        };
        let state = AuthState::new(config).with_principal_resolver(Arc::new(TestResolver {
            space_id: SpaceId::new(
                Uuid::parse_str("00000000-0000-0000-0000-0000000000b2").unwrap(),
            ),
        }));
        let claims = json!({
            "sub": "subject-123",
            "iss": "https://idp.example.invalid",
            "aud": "lanting",
            "exp": Utc::now().timestamp() + 3600,
            "tenant_id": "00000000-0000-0000-0000-0000000000a1",
            "user_id": "00000000-0000-0000-0000-0000000000c3",
            "email": "member@example.invalid"
        });
        let mut header = Header::new(Algorithm::HS256);
        header.kid = Some("test-key".to_owned());
        let token = encode(&header, &claims, &EncodingKey::from_secret(secret).unwrap()).unwrap();

        let principal = state
            .authenticate(Some(&format!("Bearer {token}")))
            .await
            .expect("valid OIDC token");
        assert_eq!(
            principal,
            Principal {
                tenant_id: TenantId::new(
                    Uuid::parse_str("00000000-0000-0000-0000-0000000000a1").unwrap()
                ),
                space_id: SpaceId::new(
                    Uuid::parse_str("00000000-0000-0000-0000-0000000000b2").unwrap()
                ),
                user_id: UserId::new(
                    Uuid::parse_str("00000000-0000-0000-0000-0000000000c3").unwrap()
                ),
                role: Role::Member,
            }
        );
        state
            .authenticate(Some(&format!("Bearer {token}")))
            .await
            .expect("cached JWKS authenticates the second request");
        server.abort();
    }

    #[tokio::test]
    async fn oidc_rejects_wrong_audience() {
        use base64::Engine;
        use base64::engine::general_purpose::URL_SAFE_NO_PAD;
        use chrono::Utc;
        use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
        use serde_json::json;

        let secret = b"lanting-oidc-test-secret-32-bytes";
        let (base_url, server) = serve_jwks(json!({
            "keys": [{
                "kty": "oct",
                "kid": "test-key",
                "alg": "HS256",
                "k": URL_SAFE_NO_PAD.encode(secret)
            }]
        }))
        .await;
        let state = AuthState::new(AuthConfig {
            oidc: Some(OidcConfig {
                issuer: "https://idp.example.invalid".to_owned(),
                audience: "lanting".to_owned(),
                client_id: "lanting-client".to_owned(),
                default_tenant_id: None,
                jwks_url: Some(format!("{base_url}/jwks")),
            }),
            ..AuthConfig::from_lookup(|_| None)
        });
        let claims = json!({
            "sub": "subject-123",
            "iss": "https://idp.example.invalid",
            "aud": "other-client",
            "exp": Utc::now().timestamp() + 3600,
            "tenant_id": "00000000-0000-0000-0000-0000000000a1",
            "space_id": "00000000-0000-0000-0000-0000000000b2",
            "role": "member"
        });
        let mut header = Header::new(Algorithm::HS256);
        header.kid = Some("test-key".to_owned());
        let token = encode(&header, &claims, &EncodingKey::from_secret(secret).unwrap()).unwrap();
        assert_eq!(
            state.authenticate(Some(&format!("Bearer {token}"))).await,
            Err(AuthError::InvalidToken)
        );
        server.abort();
    }

    #[tokio::test]
    async fn oidc_identity_resolution_uses_the_requested_space() {
        use base64::Engine;
        use base64::engine::general_purpose::URL_SAFE_NO_PAD;
        use chrono::Utc;
        use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
        use serde_json::json;

        let secret = b"lanting-oidc-test-secret-32-bytes";
        let (base_url, server) = serve_jwks(json!({
            "keys": [{
                "kty": "oct",
                "kid": "test-key",
                "alg": "HS256",
                "k": URL_SAFE_NO_PAD.encode(secret)
            }]
        }))
        .await;
        let config = AuthConfig {
            oidc: Some(OidcConfig {
                issuer: "https://idp.example.invalid".to_owned(),
                audience: "lanting".to_owned(),
                client_id: "lanting-client".to_owned(),
                default_tenant_id: Some(TenantId::new(
                    Uuid::parse_str("00000000-0000-0000-0000-0000000000a1").unwrap(),
                )),
                jwks_url: Some(format!("{base_url}/jwks")),
            }),
            ..AuthConfig::from_lookup(|_| None)
        };
        let state = AuthState::new(config).with_principal_resolver(Arc::new(TestResolver {
            space_id: SpaceId::new(
                Uuid::parse_str("00000000-0000-0000-0000-0000000000b2").unwrap(),
            ),
        }));
        let claims = json!({
            "sub": "subject-123",
            "iss": "https://idp.example.invalid",
            "aud": "lanting",
            "exp": Utc::now().timestamp() + 3600,
            "email": "member@example.invalid",
            "email_verified": true
        });
        let mut header = Header::new(Algorithm::HS256);
        header.kid = Some("test-key".to_owned());
        let token = encode(&header, &claims, &EncodingKey::from_secret(secret).unwrap()).unwrap();
        let requested =
            SpaceId::new(Uuid::parse_str("00000000-0000-0000-0000-0000000000c4").unwrap());
        let identity = state
            .identity(Some(&format!("Bearer {token}")))
            .await
            .unwrap();
        assert!(identity.email_verified);
        let principal = state
            .authenticate_with_space(Some(&format!("Bearer {token}")), Some(requested))
            .await
            .unwrap();
        assert_eq!(
            principal.tenant_id.to_string(),
            "00000000-0000-0000-0000-0000000000a1"
        );
        assert_eq!(principal.space_id, requested);
        server.abort();
    }
}
