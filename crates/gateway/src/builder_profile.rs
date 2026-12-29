//! Builder profile validation and DNS-over-HTTPS domain verification.

use std::net::IpAddr;

use async_trait::async_trait;
use serde::Deserialize;
use url::Url;

/// Default DNS-over-HTTPS JSON endpoint.
pub const DEFAULT_DOH_URL: &str = "https://cloudflare-dns.com/dns-query";
/// Environment override for the DNS-over-HTTPS endpoint.
pub const ENV_DOH_URL: &str = "LANTING_DOH_URL";
const MAX_WEBSITE_URL_CHARS: usize = 2_000;
const MAX_DOMAIN_CHARS: usize = 253;

/// Normalized public website and its hostname.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NormalizedBuilderWebsite {
    /// Normalized absolute URL.
    pub url: String,
    /// Lowercase hostname used for DNS verification.
    pub domain: String,
}

/// Validates a public builder website and extracts its domain.
pub fn normalize_builder_website(raw: &str) -> Result<NormalizedBuilderWebsite, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("website_url must not be empty".to_owned());
    }
    if raw.chars().count() > MAX_WEBSITE_URL_CHARS {
        return Err(format!(
            "website_url must be at most {MAX_WEBSITE_URL_CHARS} characters"
        ));
    }
    let parsed = Url::parse(raw).map_err(|_| "website_url must be an absolute URL".to_owned())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("website_url must use http or https".to_owned());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("website_url must not contain credentials".to_owned());
    }
    let domain = parsed
        .host_str()
        .ok_or_else(|| "website_url must include a hostname".to_owned())?
        .trim_end_matches('.')
        .to_ascii_lowercase();
    validate_domain(&domain, "website_url")?;
    Ok(NormalizedBuilderWebsite {
        url: parsed.to_string(),
        domain,
    })
}

/// Normalizes and validates a public workspace email domain.
pub fn normalize_domain(raw: &str) -> Result<String, String> {
    let domain = raw.trim().trim_end_matches('.').to_ascii_lowercase();
    validate_domain(&domain, "domain")?;
    Ok(domain)
}

fn validate_domain(domain: &str, field: &str) -> Result<(), String> {
    if domain.is_empty()
        || domain == "localhost"
        || domain.parse::<IpAddr>().is_ok()
        || domain.chars().count() > MAX_DOMAIN_CHARS
        || !domain.contains('.')
    {
        return Err(format!("{field} must use a public domain name"));
    }
    for label in domain.split('.') {
        if label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        {
            return Err(format!("{field} contains an invalid domain name"));
        }
    }
    Ok(())
}

/// DNS record name that must contain [`verification_value`].
pub fn verification_record(domain: &str) -> String {
    format!("_lanting.{domain}")
}

/// Exact TXT value expected by the verifier.
pub fn verification_value(token: &str) -> String {
    format!("lanting-verification={token}")
}

/// Creates a new public verification token.
pub fn new_verification_token() -> String {
    format!("lanting-verify-{:032x}", uuid::Uuid::new_v4().as_u128())
}

/// Verifies one builder domain.
#[async_trait]
pub trait BuilderDomainVerifier: Send + Sync {
    /// Returns whether the expected TXT value is visible.
    async fn verify(&self, domain: &str, token: &str) -> Result<bool, String>;
}

/// DNS-over-HTTPS JSON verifier.
pub struct HttpBuilderDomainVerifier {
    client: reqwest::Client,
    endpoint: String,
}

impl HttpBuilderDomainVerifier {
    /// Builds a verifier for an explicit endpoint.
    pub fn new(endpoint: impl Into<String>) -> Self {
        Self {
            client: reqwest::Client::new(),
            endpoint: endpoint.into(),
        }
    }

    /// Builds a verifier from [`ENV_DOH_URL`] or [`DEFAULT_DOH_URL`].
    pub fn from_env() -> Self {
        Self::new(
            std::env::var(ENV_DOH_URL)
                .ok()
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| DEFAULT_DOH_URL.to_owned()),
        )
    }
}

#[async_trait]
impl BuilderDomainVerifier for HttpBuilderDomainVerifier {
    async fn verify(&self, domain: &str, token: &str) -> Result<bool, String> {
        let record = verification_record(domain);
        let response = self
            .client
            .get(&self.endpoint)
            .query(&[("name", record.as_str()), ("type", "TXT")])
            .header("accept", "application/dns-json")
            .send()
            .await
            .map_err(|err| format!("DNS verification request failed: {err}"))?;
        if !response.status().is_success() {
            return Err(format!(
                "DNS verification endpoint returned HTTP {}",
                response.status()
            ));
        }
        let payload: DohResponse = response
            .json()
            .await
            .map_err(|err| format!("DNS verification response was invalid: {err}"))?;
        let expected = verification_value(token);
        Ok(payload
            .answers
            .iter()
            .filter(|answer| answer.kind == 16)
            .any(|answer| txt_matches(&answer.data, &expected)))
    }
}

#[derive(Debug, Deserialize)]
struct DohResponse {
    #[serde(rename = "Answer", default)]
    answers: Vec<DohAnswer>,
}

#[derive(Debug, Deserialize)]
struct DohAnswer {
    #[serde(rename = "type")]
    kind: u16,
    data: String,
}

fn txt_matches(raw: &str, expected: &str) -> bool {
    let mut value = raw.trim().trim_matches('"').replace("\\\"", "\"");
    value = value.replace("\" \"", "");
    value.trim_matches('"') == expected
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builder_websites_are_normalized_and_private_hosts_are_rejected() {
        let normalized =
            normalize_builder_website("HTTPS://Docs.Example.COM:443/assistant").unwrap();
        assert_eq!(normalized.domain, "docs.example.com");
        assert_eq!(normalized.url, "https://docs.example.com/assistant");
        for invalid in [
            "ftp://example.com",
            "https://localhost",
            "https://127.0.0.1",
            "https://user:pass@example.com",
            "https://singlelabel/path",
        ] {
            assert!(normalize_builder_website(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn dns_txt_matching_requires_the_exact_verification_value() {
        let expected = verification_value("token-123");
        assert!(txt_matches("\"lanting-verification=token-123\"", &expected));
        assert!(txt_matches(
            "\"lanting-verification=\" \"token-123\"",
            &expected
        ));
        assert!(!txt_matches(
            "\"other=value lanting-verification=token-123\"",
            &expected
        ));
        assert_eq!(
            verification_record("docs.example.com"),
            "_lanting.docs.example.com"
        );
        assert_eq!(
            normalize_domain(" Docs.Example.COM. ").unwrap(),
            "docs.example.com"
        );
        assert!(normalize_domain("localhost").is_err());
    }

    #[tokio::test]
    async fn http_verifier_accepts_a_matching_txt_answer() {
        let app = axum::Router::new().route(
            "/dns-query",
            axum::routing::get(
                |axum::extract::Query(query): axum::extract::Query<
                    std::collections::HashMap<String, String>,
                >| async move {
                    assert_eq!(
                        query.get("name").map(String::as_str),
                        Some("_lanting.docs.example.com")
                    );
                    assert_eq!(query.get("type").map(String::as_str), Some("TXT"));
                    axum::Json(serde_json::json!({
                        "Status": 0,
                        "Answer": [{
                            "name": "_lanting.docs.example.com",
                            "type": 16,
                            "TTL": 60,
                            "data": "\"lanting-verification=token-123\""
                        }]
                    }))
                },
            ),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let verifier = HttpBuilderDomainVerifier::new(format!("http://{addr}/dns-query"));
        assert!(
            verifier
                .verify("docs.example.com", "token-123")
                .await
                .unwrap()
        );
        assert!(!verifier.verify("docs.example.com", "wrong").await.unwrap());
    }
}
