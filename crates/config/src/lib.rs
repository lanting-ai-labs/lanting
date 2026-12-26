//! Environment-driven configuration for the lanting platform.
//!
//! Every field has a non-secret default so the platform can boot on a
//! developer machine without extra setup. Credentials are only ever read from
//! the environment; this crate contains no literal secrets.
//!
//! `Debug` never prints a credential: `s3_secret_key` is masked, and the
//! password embedded in `database_url` / `redis_url` is replaced with
//! `<redacted>`.

use std::env;
use std::fmt;

use url::Url;

const ENV_DATABASE_URL: &str = "LANTING_DATABASE_URL";
const ENV_REDIS_URL: &str = "LANTING_REDIS_URL";
const ENV_BIND_ADDR: &str = "LANTING_BIND_ADDR";
const ENV_OIDC_ISSUER: &str = "LANTING_OIDC_ISSUER";
const ENV_OIDC_AUDIENCE: &str = "LANTING_OIDC_AUDIENCE";
const ENV_S3_ENDPOINT: &str = "LANTING_S3_ENDPOINT";
const ENV_S3_REGION: &str = "LANTING_S3_REGION";
const ENV_S3_BUCKET: &str = "LANTING_S3_BUCKET";
const ENV_S3_ACCESS_KEY: &str = "LANTING_S3_ACCESS_KEY";
const ENV_S3_SECRET_KEY: &str = "LANTING_S3_SECRET_KEY";
const ENV_LOG_LEVEL: &str = "LANTING_LOG_LEVEL";

/// Default Postgres connection string.
///
/// It points at the application role `lanting_app`, not at the cluster superuser:
/// a superuser bypasses row level security, which would silently disable the
/// tenant isolation of `crates/store`. The credential is the obvious local
/// placeholder from `deploy/docker-compose.yml` (local development only).
const DEFAULT_DATABASE_URL: &str =
    "postgres://lanting_app:lanting_app_dev_changeme@localhost:5432/lanting";
const DEFAULT_REDIS_URL: &str = "redis://localhost:6379";
const DEFAULT_BIND_ADDR: &str = "127.0.0.1:8080";
const DEFAULT_S3_REGION: &str = "us-east-1";
const DEFAULT_S3_BUCKET: &str = "lanting";
const DEFAULT_LOG_LEVEL: &str = "info";

/// Runtime configuration, loaded from environment variables.
///
/// Variables that are unset or empty fall back to the defaults above; optional
/// integrations (OIDC, S3) stay `None` until they are configured.
#[derive(Clone, PartialEq, Eq)]
pub struct Config {
    /// Postgres connection string.
    pub database_url: String,
    /// Redis connection string.
    pub redis_url: String,
    /// Address the HTTP server binds to.
    pub bind_addr: String,
    /// Expected `iss` claim of OIDC tokens.
    pub oidc_issuer: Option<String>,
    /// Expected `aud` claim of OIDC tokens.
    pub oidc_audience: Option<String>,
    /// S3-compatible endpoint URL.
    pub s3_endpoint: Option<String>,
    /// S3 region.
    pub s3_region: String,
    /// S3 bucket used for file storage.
    pub s3_bucket: String,
    /// S3 access key id.
    pub s3_access_key: Option<String>,
    /// S3 secret access key (never logged).
    pub s3_secret_key: Option<String>,
    /// Log filter directive, e.g. `info` or `lanting_server=debug,info`.
    pub log_level: String,
}

impl Config {
    /// Reads the configuration from the process environment.
    pub fn from_env() -> Self {
        Self::from_lookup(|key| env::var(key).ok())
    }

    /// Shared implementation so tests can inject a fake environment.
    fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Self {
        let var = |key: &str| lookup(key).filter(|value| !value.is_empty());

        Self {
            database_url: var(ENV_DATABASE_URL).unwrap_or_else(|| DEFAULT_DATABASE_URL.to_owned()),
            redis_url: var(ENV_REDIS_URL).unwrap_or_else(|| DEFAULT_REDIS_URL.to_owned()),
            bind_addr: var(ENV_BIND_ADDR).unwrap_or_else(|| DEFAULT_BIND_ADDR.to_owned()),
            oidc_issuer: var(ENV_OIDC_ISSUER),
            oidc_audience: var(ENV_OIDC_AUDIENCE),
            s3_endpoint: var(ENV_S3_ENDPOINT),
            s3_region: var(ENV_S3_REGION).unwrap_or_else(|| DEFAULT_S3_REGION.to_owned()),
            s3_bucket: var(ENV_S3_BUCKET).unwrap_or_else(|| DEFAULT_S3_BUCKET.to_owned()),
            s3_access_key: var(ENV_S3_ACCESS_KEY),
            s3_secret_key: var(ENV_S3_SECRET_KEY),
            log_level: var(ENV_LOG_LEVEL).unwrap_or_else(|| DEFAULT_LOG_LEVEL.to_owned()),
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self::from_lookup(|_| None)
    }
}

/// The placeholder that replaces every credential in a rendered value.
const REDACTED: &str = "<redacted>";

/// Renders a connection URL with its password replaced by `<redacted>`.
///
/// Connection strings routinely embed a credential
/// (`postgres://user:password@host:5432/db`), so printing one verbatim leaks
/// it into logs and panic messages. The URL is parsed instead of pattern
/// matched, so an unusual layout (percent encoding, an empty user name, a
/// query string) is handled correctly.
///
/// A URL that does not parse is replaced as a whole: an unparsable value may
/// still carry a credential that cannot be located reliably.
fn redact_url(raw: &str) -> String {
    let Ok(url) = Url::parse(raw) else {
        return REDACTED.to_owned();
    };

    // Nothing to hide when there is no password component.
    if url.password().is_none() {
        return raw.to_owned();
    }

    // `Url` percent-encodes `<` and `>` inside the userinfo, so the password is
    // spliced into the rendered string rather than set back on the parsed URL.
    let mut redacted = String::with_capacity(raw.len());
    redacted.push_str(url.scheme());
    redacted.push_str("://");
    redacted.push_str(url.username());
    redacted.push(':');
    redacted.push_str(REDACTED);
    redacted.push('@');
    redacted.push_str(&url[url::Position::BeforeHost..]);

    redacted
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("database_url", &redact_url(&self.database_url))
            .field("redis_url", &redact_url(&self.redis_url))
            .field("bind_addr", &self.bind_addr)
            .field("oidc_issuer", &self.oidc_issuer)
            .field("oidc_audience", &self.oidc_audience)
            .field("s3_endpoint", &self.s3_endpoint)
            .field("s3_region", &self.s3_region)
            .field("s3_bucket", &self.s3_bucket)
            .field("s3_access_key", &self.s3_access_key)
            .field(
                "s3_secret_key",
                &self.s3_secret_key.as_ref().map(|_| REDACTED),
            )
            .field("log_level", &self.log_level)
            .finish()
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
    fn defaults_are_usable_without_environment() {
        let config = Config::default();
        assert_eq!(config.database_url, DEFAULT_DATABASE_URL);
        assert_eq!(config.redis_url, DEFAULT_REDIS_URL);
        assert_eq!(config.bind_addr, DEFAULT_BIND_ADDR);
        assert_eq!(config.s3_region, DEFAULT_S3_REGION);
        assert_eq!(config.s3_bucket, DEFAULT_S3_BUCKET);
        assert_eq!(config.log_level, DEFAULT_LOG_LEVEL);
        assert!(config.oidc_issuer.is_none());
        assert!(config.oidc_audience.is_none());
        assert!(config.s3_endpoint.is_none());
        assert!(config.s3_access_key.is_none());
        assert!(config.s3_secret_key.is_none());
    }

    #[test]
    fn environment_overrides_defaults_and_ignores_empty_values() {
        let env = lookup_from(&[
            (ENV_DATABASE_URL, "postgres://db.internal:5432/lanting"),
            (ENV_REDIS_URL, ""),
            (ENV_BIND_ADDR, "0.0.0.0:9000"),
            (ENV_OIDC_ISSUER, "https://idp.example.invalid"),
            (ENV_OIDC_AUDIENCE, "lanting"),
            (ENV_S3_ENDPOINT, "https://s3.example.invalid"),
            (ENV_S3_REGION, "eu-west-1"),
            (ENV_S3_BUCKET, "artifacts"),
            (ENV_S3_ACCESS_KEY, "access-key-from-env"),
            (ENV_S3_SECRET_KEY, "secret-key-from-env"),
            (ENV_LOG_LEVEL, "debug"),
        ]);

        let config = Config::from_lookup(env);

        assert_eq!(config.database_url, "postgres://db.internal:5432/lanting");
        assert_eq!(config.redis_url, DEFAULT_REDIS_URL);
        assert_eq!(config.bind_addr, "0.0.0.0:9000");
        assert_eq!(
            config.oidc_issuer.as_deref(),
            Some("https://idp.example.invalid")
        );
        assert_eq!(config.oidc_audience.as_deref(), Some("lanting"));
        assert_eq!(
            config.s3_endpoint.as_deref(),
            Some("https://s3.example.invalid")
        );
        assert_eq!(config.s3_region, "eu-west-1");
        assert_eq!(config.s3_bucket, "artifacts");
        assert_eq!(config.s3_access_key.as_deref(), Some("access-key-from-env"));
        assert_eq!(config.s3_secret_key.as_deref(), Some("secret-key-from-env"));
        assert_eq!(config.log_level, "debug");
    }

    #[test]
    fn debug_output_redacts_the_s3_secret_key() {
        let env = lookup_from(&[(ENV_S3_SECRET_KEY, "secret-key-from-env")]);
        let rendered = format!("{:?}", Config::from_lookup(env));
        assert!(rendered.contains("<redacted>"));
        assert!(!rendered.contains("secret-key-from-env"));
    }

    #[test]
    fn debug_output_redacts_the_passwords_in_the_connection_urls() {
        let env = lookup_from(&[
            (
                ENV_DATABASE_URL,
                "postgres://lanting_app:db-password-from-env@localhost:5432/lanting",
            ),
            (
                ENV_REDIS_URL,
                "redis://:redis-password-from-env@localhost:6379",
            ),
        ]);

        let rendered = format!("{:?}", Config::from_lookup(env));

        assert!(rendered.contains("<redacted>"));
        assert!(!rendered.contains("db-password-from-env"));
        assert!(!rendered.contains("redis-password-from-env"));
        // The rest of the URL stays readable, which is what makes the log line
        // useful in the first place.
        assert!(rendered.contains("localhost:5432/lanting"));
        assert!(rendered.contains("localhost:6379"));
    }

    #[test]
    fn debug_output_redacts_the_default_database_password() {
        let rendered = format!("{:?}", Config::default());
        assert!(!rendered.contains("lanting_app_dev_changeme"));
        assert!(rendered.contains("postgres://lanting_app:<redacted>@localhost:5432/lanting"));
    }

    #[test]
    fn debug_output_redacts_an_unparsable_url_as_a_whole() {
        let env = lookup_from(&[(ENV_DATABASE_URL, "not a url carrying a password")]);
        let rendered = format!("{:?}", Config::from_lookup(env));
        assert!(!rendered.contains("carrying a password"));
        assert!(rendered.contains("<redacted>"));
    }

    #[test]
    fn a_url_without_a_password_is_printed_unchanged() {
        assert_eq!(
            redact_url("postgres://localhost:5432/lanting"),
            "postgres://localhost:5432/lanting"
        );
        assert_eq!(
            redact_url("postgres://lanting_app@localhost:5432/lanting?sslmode=disable"),
            "postgres://lanting_app@localhost:5432/lanting?sslmode=disable"
        );
    }

    #[test]
    fn redaction_keeps_the_username_and_the_path() {
        assert_eq!(
            redact_url("postgres://lanting_app:hunter2@localhost:5432/lanting?sslmode=disable"),
            "postgres://lanting_app:<redacted>@localhost:5432/lanting?sslmode=disable"
        );
    }
}
