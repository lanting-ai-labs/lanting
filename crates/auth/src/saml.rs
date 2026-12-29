//! Environment-configured SAML 2.0 Service Provider.

use std::fmt;

use chrono::{DateTime, Duration, Utc};
use jsonwebtoken::{
    Algorithm, DecodingKey, EncodingKey, Header, Validation, decode, decode_header, encode,
};
use lanting_types::{TenantId, UserId};
use samael::prelude::*;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{AuthError, AuthenticatedIdentity};

const SAML_TOKEN_ISSUER: &str = "lanting:saml";
const SAML_TOKEN_AUDIENCE: &str = "lanting";
const SAML_SESSION_TTL_SECONDS: usize = 8 * 60 * 60;
const MAX_SAML_METADATA_BYTES: usize = 1024 * 1024;

/// SAML 2.0 Service Provider settings.
#[derive(Clone, PartialEq, Eq)]
pub struct SamlConfig {
    /// SP entity id advertised in metadata and AuthnRequests.
    pub entity_id: String,
    /// Assertion Consumer Service URL.
    pub acs_url: String,
    /// Tenant all successful SAML logins resolve into.
    pub default_tenant_id: TenantId,
    /// Attribute carrying the user's verified email address.
    pub email_attribute: String,
    /// Attribute carrying the user's display name.
    pub display_name_attribute: String,
    /// IdP metadata XML.
    metadata_xml: String,
    /// HMAC secret for Lanting session JWTs.
    session_secret: Vec<u8>,
}

impl SamlConfig {
    /// Creates a validated SAML configuration.
    pub fn new(
        entity_id: impl Into<String>,
        acs_url: impl Into<String>,
        default_tenant_id: TenantId,
        email_attribute: impl Into<String>,
        display_name_attribute: impl Into<String>,
        metadata_xml: impl Into<String>,
        session_secret: impl AsRef<[u8]>,
    ) -> Result<Self, String> {
        let entity_id = entity_id.into();
        let acs_url = acs_url.into();
        let metadata_xml = metadata_xml.into();
        if entity_id.trim().is_empty() || acs_url.trim().is_empty() {
            return Err("SAML entity id and ACS URL must not be empty".to_owned());
        }
        if metadata_xml.len() > MAX_SAML_METADATA_BYTES {
            return Err("SAML IdP metadata must be at most 1 MiB".to_owned());
        }
        if metadata_xml.trim().is_empty() {
            return Err("SAML IdP metadata must not be empty".to_owned());
        }
        let secret = session_secret.as_ref();
        if secret.len() < 32 {
            return Err("SAML session secret must be at least 32 bytes".to_owned());
        }
        Ok(Self {
            entity_id,
            acs_url,
            default_tenant_id,
            email_attribute: email_attribute.into(),
            display_name_attribute: display_name_attribute.into(),
            metadata_xml,
            session_secret: secret.to_vec(),
        })
    }
}

impl fmt::Debug for SamlConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SamlConfig")
            .field("entity_id", &self.entity_id)
            .field("acs_url", &self.acs_url)
            .field("default_tenant_id", &self.default_tenant_id)
            .field("email_attribute", &self.email_attribute)
            .field("display_name_attribute", &self.display_name_attribute)
            .field("metadata_bytes", &self.metadata_xml.len())
            .field("session_secret", &"<redacted>")
            .finish()
    }
}

/// Non-secret SAML endpoints safe to expose to clients.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PublicSamlConfig {
    /// SP-initiated login endpoint.
    pub login_path: String,
    /// One-time authorization-code exchange endpoint.
    pub exchange_path: String,
    /// SP metadata endpoint for IdP configuration.
    pub metadata_path: String,
}

/// Result of starting a SAML login.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SamlLoginAction {
    /// Redirect the browser to this IdP URL.
    Redirect(String),
    /// Render this self-submitting HTML form to the IdP.
    Post(String),
}

/// Prepared SP-initiated login that must be persisted before redirecting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SamlLoginStart {
    /// Redirect or POST form to send to the IdP.
    pub action: SamlLoginAction,
    /// AuthnRequest id expected in the SAML response.
    pub request_id: String,
    /// Opaque RelayState value, at most 80 characters.
    pub relay_state: String,
    /// Pending request expiration.
    pub expires_at: DateTime<Utc>,
}

/// Verified identity extracted from a SAML assertion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SamlAssertion {
    /// Assertion id used for replay protection.
    pub assertion_id: String,
    /// Stable identity issuer (`saml:<idp entity id>`).
    pub issuer: String,
    /// SAML NameID subject.
    pub subject: String,
    /// Verified email address.
    pub email: String,
    /// Display name.
    pub display_name: String,
    /// Time until which the assertion id must remain in the replay cache.
    pub replay_until: DateTime<Utc>,
}

/// Identity used to issue a Lanting SAML session token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SamlSessionIdentity {
    /// Selected tenant.
    pub tenant_id: TenantId,
    /// Provisioned local user.
    pub user_id: UserId,
    /// Bound identity issuer.
    pub issuer: String,
    /// SAML NameID subject.
    pub subject: String,
    /// Verified email.
    pub email: String,
    /// Display name.
    pub display_name: String,
}

/// OAuth-style token response returned by the SAML exchange endpoint.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SamlTokenResponse {
    /// Signed Lanting session token.
    pub access_token: String,
    /// Always `Bearer`.
    pub token_type: &'static str,
    /// Lifetime in seconds.
    pub expires_in: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SamlSessionClaims {
    iss: String,
    aud: String,
    sub: String,
    tenant_id: String,
    user_id: String,
    email: String,
    name: String,
    idp: String,
    iat: usize,
    exp: usize,
}

/// Built SAML Service Provider and its secret-bearing configuration.
#[derive(Clone)]
pub struct SamlRuntime {
    sp: ServiceProvider,
    idp_entity_id: String,
    config: SamlConfig,
}

impl fmt::Debug for SamlRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SamlRuntime")
            .field("idp_entity_id", &self.idp_entity_id)
            .field("config", &self.config)
            .finish()
    }
}

impl SamlRuntime {
    /// Builds the SP from IdP metadata.
    pub fn new(config: SamlConfig) -> Result<Self, String> {
        let metadata = EntityDescriptor::from_xml(&config.metadata_xml)
            .map_err(|error| format!("invalid SAML IdP metadata: {error}"))?;
        let idp_entity_id = metadata.entity_id.clone();
        let sp = ServiceProvider::builder(&config.entity_id, &config.acs_url)
            .want_assertions_signed(true)
            .require_assertions_signed(true)
            .enforce_certificate_validity(true)
            .build_with_idp(metadata)
            .map_err(|error| format!("invalid SAML Service Provider configuration: {error}"))?;
        Ok(Self {
            sp,
            idp_entity_id,
            config,
        })
    }

    /// Generates SP metadata XML.
    pub fn metadata_xml(&self) -> Result<String, AuthError> {
        let metadata = self.sp.metadata().map_err(|_| AuthError::Misconfigured)?;
        metadata
            .to_xml_document()
            .map_err(|_| AuthError::Misconfigured)
    }

    /// Prepares SP-initiated login and returns the pending request metadata.
    pub fn start_login(&self) -> Result<SamlLoginStart, AuthError> {
        let (sso_url, post_binding) = if let Some(url) = self.sp.idp_sso_url(Binding::HttpRedirect)
        {
            (url.to_owned(), false)
        } else if let Some(url) = self.sp.idp_sso_url(Binding::HttpPost) {
            (url.to_owned(), true)
        } else {
            return Err(AuthError::Misconfigured);
        };
        let request = self
            .sp
            .make_authn_request(&sso_url)
            .map_err(|_| AuthError::Misconfigured)?;
        let relay_state = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let action = if post_binding {
            self.sp
                .post_authn_request(&request, &relay_state)
                .map(|form| SamlLoginAction::Post(form.to_html_form()))
                .map_err(|_| AuthError::Misconfigured)?
        } else {
            self.sp
                .redirect_authn_request(&request, &relay_state)
                .map(SamlLoginAction::Redirect)
                .map_err(|_| AuthError::Misconfigured)?
        };
        Ok(SamlLoginStart {
            action,
            request_id: request.id,
            relay_state,
            expires_at: Utc::now() + Duration::minutes(10),
        })
    }

    /// Verifies the signed SAML response against the expected request id.
    pub fn complete_response(
        &self,
        encoded_response: &str,
        request_id: &str,
    ) -> Result<SamlAssertion, AuthError> {
        let verified = self
            .sp
            .parse_post_response(encoded_response, ExpectedRequest::One(request_id))
            .map_err(|_| AuthError::InvalidToken)?;
        let subject = verified
            .subject_name_id()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or(AuthError::InvalidToken)?;
        let email = [
            Some(self.config.email_attribute.as_str()),
            Some("email"),
            Some("mail"),
            Some("emailAddress"),
        ]
        .into_iter()
        .flatten()
        .find_map(|name| {
            verified
                .attribute(name)
                .map(str::trim)
                .filter(|value| !value.is_empty())
        })
        .or_else(|| subject.contains('@').then_some(subject))
        .ok_or(AuthError::InvalidToken)?
        .to_ascii_lowercase();
        let display_name = [
            Some(self.config.display_name_attribute.as_str()),
            Some("displayName"),
            Some("name"),
        ]
        .into_iter()
        .flatten()
        .find_map(|name| {
            verified
                .attribute(name)
                .map(str::trim)
                .filter(|value| !value.is_empty())
        })
        .unwrap_or(email.as_str())
        .to_owned();
        let replay_seconds = verified.replay_until().as_second();
        let replay_until =
            DateTime::<Utc>::from_timestamp(replay_seconds, 0).ok_or(AuthError::InvalidToken)?;
        let assertion = SamlAssertion {
            assertion_id: verified.assertion_id().to_owned(),
            issuer: format!("saml:{}", self.idp_entity_id),
            subject: subject.to_owned(),
            email,
            display_name,
            replay_until,
        };
        Ok(assertion)
    }

    /// Issues a short-lived signed Lanting session token.
    pub fn issue_session_token(
        &self,
        identity: &SamlSessionIdentity,
    ) -> Result<SamlTokenResponse, AuthError> {
        let now = Utc::now().timestamp().max(0) as usize;
        let claims = SamlSessionClaims {
            iss: SAML_TOKEN_ISSUER.to_owned(),
            aud: SAML_TOKEN_AUDIENCE.to_owned(),
            sub: identity.subject.clone(),
            tenant_id: identity.tenant_id.to_string(),
            user_id: identity.user_id.to_string(),
            email: identity.email.clone(),
            name: identity.display_name.clone(),
            idp: identity.issuer.clone(),
            iat: now,
            exp: now + SAML_SESSION_TTL_SECONDS,
        };
        let key = EncodingKey::from_secret(&self.config.session_secret)
            .map_err(|_| AuthError::Misconfigured)?;
        let access_token = encode(&Header::new(Algorithm::HS256), &claims, &key)
            .map_err(|_| AuthError::Misconfigured)?;
        Ok(SamlTokenResponse {
            access_token,
            token_type: "Bearer",
            expires_in: SAML_SESSION_TTL_SECONDS,
        })
    }

    /// Verifies a Lanting-issued SAML session token.
    pub fn authenticate_session(&self, token: &str) -> Result<AuthenticatedIdentity, AuthError> {
        let header = decode_header(token).map_err(|_| AuthError::InvalidToken)?;
        if header.alg != Algorithm::HS256 {
            return Err(AuthError::InvalidToken);
        }
        let mut validation = Validation::new(Algorithm::HS256);
        validation.leeway = 30;
        validation.set_issuer(&[SAML_TOKEN_ISSUER]);
        validation.set_audience(&[SAML_TOKEN_AUDIENCE]);
        validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
        let key = DecodingKey::from_secret(&self.config.session_secret)
            .map_err(|_| AuthError::Misconfigured)?;
        let claims = decode::<SamlSessionClaims>(token, &key, &validation)
            .map_err(|_| AuthError::InvalidToken)?
            .claims;
        let tenant_id = TenantId::new(
            claims
                .tenant_id
                .parse()
                .map_err(|_| AuthError::InvalidToken)?,
        );
        let user_id = UserId::new(
            claims
                .user_id
                .parse()
                .map_err(|_| AuthError::InvalidToken)?,
        );
        Ok(AuthenticatedIdentity {
            tenant_id,
            user_id,
            issuer: claims.idp,
            subject: claims.sub,
            email: Some(claims.email.to_ascii_lowercase()),
            email_verified: true,
            display_name: Some(claims.name),
            is_dev: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use base64::Engine as _;
    use uuid::Uuid;

    use super::*;

    const SP_ENTITY: &str = "https://lanting.example.test/auth/saml/metadata";
    const SP_ACS: &str = "https://lanting.example.test/auth/saml/acs";
    const IDP_ENTITY: &str = "https://idp.example.test";
    const IDP_SSO: &str = "https://idp.example.test/sso";

    fn test_runtime() -> (SamlRuntime, IdentityProvider) {
        let key = PrivateKey::generate(KeySpec::Rsa2048).expect("generate IdP key");
        let idp = IdentityProvider::with_self_signed(key, &CertificateParams::new(IDP_ENTITY, 365))
            .expect("self-signed IdP");
        let metadata = format!(
            r#"<md:EntityDescriptor xmlns:md="urn:oasis:names:tc:SAML:2.0:metadata" entityID="{IDP_ENTITY}">
  <md:IDPSSODescriptor protocolSupportEnumeration="urn:oasis:names:tc:SAML:2.0:protocol">
    <md:KeyDescriptor use="signing">
      <ds:KeyInfo xmlns:ds="http://www.w3.org/2000/09/xmldsig#">
        <ds:X509Data><ds:X509Certificate>{}</ds:X509Certificate></ds:X509Data>
      </ds:KeyInfo>
    </md:KeyDescriptor>
    <md:SingleSignOnService Binding="urn:oasis:names:tc:SAML:2.0:bindings:HTTP-Redirect" Location="{IDP_SSO}"/>
  </md:IDPSSODescriptor>
</md:EntityDescriptor>"#,
            idp.certificate().to_base64()
        );
        let config = SamlConfig::new(
            SP_ENTITY,
            SP_ACS,
            TenantId::new(Uuid::from_u128(0x1234)),
            "email",
            "displayName",
            metadata,
            "test-saml-session-secret-32-bytes!!",
        )
        .expect("valid SAML config");
        (SamlRuntime::new(config).expect("build SAML runtime"), idp)
    }

    #[test]
    fn signed_response_verifies_and_extracts_identity() {
        let (runtime, idp) = test_runtime();
        let start = runtime.start_login().expect("start login");
        let SamlLoginAction::Redirect(redirect) = &start.action else {
            panic!("expected HTTP-Redirect login");
        };
        assert!(redirect.starts_with(IDP_SSO));
        assert!(start.relay_state.len() <= 80);
        let attributes = [
            ResponseAttribute::new("email", "Alice@Example.Test"),
            ResponseAttribute::new("displayName", "Alice"),
        ];
        let params = AuthnResponseParams::new(IDP_ENTITY, SP_ENTITY, SP_ACS, "alice-subject")
            .in_response_to(&start.request_id)
            .attributes(&attributes)
            .signing(ResponseSigning::ResponseAndAssertion);
        let xml = idp
            .sign_authn_response(&params)
            .expect("sign SAML response");
        let encoded = base64::engine::general_purpose::STANDARD.encode(xml.as_bytes());
        let assertion = runtime
            .complete_response(&encoded, &start.request_id)
            .expect("verify response");
        assert_eq!(assertion.issuer, format!("saml:{IDP_ENTITY}"));
        assert_eq!(assertion.subject, "alice-subject");
        assert_eq!(assertion.email, "alice@example.test");
        assert_eq!(assertion.display_name, "Alice");
        assert!(assertion.replay_until > Utc::now());
    }

    #[test]
    fn tampered_session_tokens_are_rejected() {
        let (runtime, _) = test_runtime();
        let token = runtime
            .issue_session_token(&SamlSessionIdentity {
                tenant_id: TenantId::new(Uuid::from_u128(0x1234)),
                user_id: UserId::new(Uuid::from_u128(0x5678)),
                issuer: format!("saml:{IDP_ENTITY}"),
                subject: "alice-subject".to_owned(),
                email: "alice@example.test".to_owned(),
                display_name: "Alice".to_owned(),
            })
            .expect("issue token");
        let identity = runtime
            .authenticate_session(&token.access_token)
            .expect("verify token");
        assert_eq!(identity.user_id, UserId::new(Uuid::from_u128(0x5678)));
        assert_eq!(identity.subject, "alice-subject");
        assert_eq!(identity.email.as_deref(), Some("alice@example.test"));
        let mut tampered = token.access_token;
        tampered.push('x');
        assert_eq!(
            runtime.authenticate_session(&tampered).unwrap_err(),
            AuthError::InvalidToken
        );
    }

    #[test]
    fn config_rejects_unbounded_or_empty_metadata() {
        let tenant = TenantId::new(Uuid::from_u128(0x1234));
        let oversized = "x".repeat(MAX_SAML_METADATA_BYTES + 1);
        assert!(
            SamlConfig::new(
                SP_ENTITY,
                SP_ACS,
                tenant,
                "email",
                "name",
                oversized,
                "x".repeat(32)
            )
            .is_err()
        );
        assert!(
            SamlConfig::new(
                SP_ENTITY,
                SP_ACS,
                tenant,
                "email",
                "name",
                "  ",
                "x".repeat(32)
            )
            .is_err()
        );
        assert!(
            SamlConfig::new(
                " ",
                SP_ACS,
                tenant,
                "email",
                "name",
                "<xml/>",
                "x".repeat(32)
            )
            .is_err()
        );
    }
}
