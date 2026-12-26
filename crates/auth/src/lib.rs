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
//! # M2: real OIDC verification (not wired up yet)
//!
//! M1 still authenticates with the dev bearer token above: OIDC is **not**
//! integrated yet and is deferred to M2. TODO(M2): replace the dev token check
//! in [`AuthState::authenticate`] with real OIDC verification. The seams are
//! already in place:
//!
//! * `lanting_config::Config::oidc_issuer` / `oidc_audience` carry the expected `iss`
//!   and `aud` claims (both `None` while OIDC is unwired, so nothing is hard
//!   coded here);
//! * [`AuthState::authenticate`] is the single place that turns a bearer token
//!   into a [`Principal`];
//! * the `jsonwebtoken` crate is already in `[workspace.dependencies]` for
//!   JWKS fetching and signature/claim validation, and the `memberships` table
//!   (`crates/store`) is the source of `space_id` / `role` for a user.
//!
//! The verification flow will be: fetch the JWKS of `oidc_issuer`, verify the
//! signature plus `exp` / `nbf` / `iss` / `aud`, resolve the `sub` claim to a
//! `users` row, then load the `memberships` row that yields the space and the
//! [`Role`].

use std::env;
use std::fmt;
use std::sync::Arc;

use axum::Json;
use axum::extract::FromRequestParts;
use axum::http::StatusCode;
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use lanting_authz::Role;
use lanting_types::{SpaceId, TenantId, UserId};
use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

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
/// The placeholder token used when `LANTING_DEV_TOKEN` is unset. Not a secret.
pub const DEFAULT_DEV_TOKEN: &str = "dev-token";
/// The default role of the dev principal.
pub const DEFAULT_DEV_ROLE: Role = Role::Owner;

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

    /// Emits the single startup log line describing the dev principal.
    ///
    /// The identifiers are logged so a developer can point a client at the
    /// right tenant; the token is never logged.
    pub fn log_startup(&self) {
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
}

impl fmt::Display for AuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingToken => f.write_str("missing bearer token"),
            Self::InvalidToken => f.write_str("invalid bearer token"),
            Self::Misconfigured => f.write_str("authentication is not configured"),
        }
    }
}

impl std::error::Error for AuthError {}

impl IntoResponse for AuthError {
    fn into_response(self) -> Response {
        let code = match self {
            Self::MissingToken | Self::InvalidToken => "unauthorized",
            Self::Misconfigured => "internal_error",
        };
        let status = match self {
            Self::MissingToken | Self::InvalidToken => StatusCode::UNAUTHORIZED,
            Self::Misconfigured => StatusCode::INTERNAL_SERVER_ERROR,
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
}

impl AuthState {
    /// Wraps an [`AuthConfig`].
    pub fn new(config: AuthConfig) -> Self {
        Self {
            config: Arc::new(config),
        }
    }

    /// The wrapped configuration.
    pub fn config(&self) -> &AuthConfig {
        &self.config
    }

    /// The principal the dev token resolves to.
    pub fn principal(&self) -> Principal {
        self.config.principal()
    }

    /// Turns an `Authorization` header value into a [`Principal`].
    ///
    /// This is the single seam where the dev token check will be replaced by
    /// OIDC verification in M2; OIDC is not integrated yet, see the crate
    /// documentation.
    pub fn authenticate(&self, authorization: Option<&str>) -> Result<Principal, AuthError> {
        let header = authorization.ok_or(AuthError::MissingToken)?;
        let token = bearer_token(header).ok_or(AuthError::MissingToken)?;

        if constant_time_eq(token.as_bytes(), self.config.token.as_bytes()) {
            Ok(self.principal())
        } else {
            Err(AuthError::InvalidToken)
        }
    }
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
        let state = parts
            .extensions
            .get::<AuthState>()
            .cloned()
            .ok_or(AuthError::Misconfigured)?;
        let header = parts
            .headers
            .get(AUTHORIZATION)
            .and_then(|value| value.to_str().ok());

        let principal = state.authenticate(header)?;
        parts.extensions.insert(principal);

        Ok(Auth(principal))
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

    #[test]
    fn defaults_use_the_placeholder_token_and_derived_ids() {
        let config = AuthConfig::from_lookup(|_| None);

        assert_eq!(config.token, DEFAULT_DEV_TOKEN);
        assert_eq!(config.role, Role::Owner);
        assert!(config.generated.any());
        assert!(config.generated.tenant_id);
        assert!(config.generated.space_id);
        assert!(config.generated.user_id);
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
        ]));

        assert_eq!(config.tenant_id.to_string(), tenant);
        assert_eq!(config.space_id.to_string(), space);
        assert_eq!(config.user_id.to_string(), user);
        assert_eq!(config.role, Role::Viewer);
        assert!(!config.generated.any());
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

    #[test]
    fn the_dev_token_authenticates_and_other_tokens_do_not() {
        let state = AuthState::new(AuthConfig::from_lookup(|_| None));

        let principal = state
            .authenticate(Some("Bearer dev-token"))
            .expect("the default dev token authenticates");
        assert_eq!(principal, state.principal());

        // The scheme is matched case insensitively.
        assert!(state.authenticate(Some("bearer dev-token")).is_ok());

        assert_eq!(
            state.authenticate(Some("Bearer wrong-token")),
            Err(AuthError::InvalidToken)
        );
        assert_eq!(
            state.authenticate(Some("dev-token")),
            Err(AuthError::MissingToken)
        );
        assert_eq!(state.authenticate(None), Err(AuthError::MissingToken));
        assert_eq!(
            state.authenticate(Some("Bearer ")),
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
    }
}
