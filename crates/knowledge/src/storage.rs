//! Minimal S3-compatible object storage with SigV4 presigned URLs.

use std::fmt;
use std::time::Duration;

use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use url::Url;

use crate::error::{KnowledgeError, Result};

type HmacSha256 = Hmac<Sha256>;

/// Default presigned URL lifetime.
pub const DEFAULT_PRESIGN_TTL: Duration = Duration::from_secs(900);
const ALGORITHM: &str = "AWS4-HMAC-SHA256";
const SERVICE: &str = "s3";

/// S3-compatible object store configuration.
#[derive(Clone)]
pub struct S3Store {
    endpoint: String,
    bucket: String,
    region: String,
    access_key: String,
    secret_key: String,
    client: reqwest::Client,
}

impl fmt::Debug for S3Store {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("S3Store")
            .field("endpoint", &self.endpoint)
            .field("bucket", &self.bucket)
            .field("region", &self.region)
            .field("access_key", &self.access_key)
            .field("secret_key", &"<redacted>")
            .finish()
    }
}

impl S3Store {
    /// Builds a store from explicit values.
    pub fn new(
        endpoint: impl Into<String>,
        bucket: impl Into<String>,
        region: impl Into<String>,
        access_key: impl Into<String>,
        secret_key: impl Into<String>,
    ) -> Self {
        Self {
            endpoint: endpoint.into().trim_end_matches('/').to_owned(),
            bucket: bucket.into(),
            region: region.into(),
            access_key: access_key.into(),
            secret_key: secret_key.into(),
            client: reqwest::Client::new(),
        }
    }

    /// Reads the `LANTING_S3_*` variables; returns `None` when incomplete.
    pub fn from_env() -> Option<Self> {
        let endpoint = nonempty("LANTING_S3_ENDPOINT")?;
        let access_key = nonempty("LANTING_S3_ACCESS_KEY")?;
        let secret_key = nonempty("LANTING_S3_SECRET_KEY")?;
        let bucket = nonempty("LANTING_S3_BUCKET").unwrap_or_else(|| "lanting".to_owned());
        let region = nonempty("LANTING_S3_REGION").unwrap_or_else(|| "us-east-1".to_owned());
        Some(Self::new(endpoint, bucket, region, access_key, secret_key))
    }

    /// Presigns a PUT URL.
    pub fn presign_put(&self, key: &str, ttl: Duration) -> Result<String> {
        self.presign_at("PUT", key, ttl, Utc::now())
    }

    /// Presigns a GET URL.
    pub fn presign_get(&self, key: &str, ttl: Duration) -> Result<String> {
        self.presign_at("GET", key, ttl, Utc::now())
    }

    /// Downloads one object using a presigned GET URL.
    pub async fn get(&self, key: &str) -> Result<Vec<u8>> {
        validate_key(key)?;
        let url = self.presign_get(key, Duration::from_secs(300))?;
        let response = self
            .client
            .get(url)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|err| KnowledgeError::ObjectStore(err.to_string()))?;
        let bytes = response
            .bytes()
            .await
            .map_err(|err| KnowledgeError::ObjectStore(err.to_string()))?;
        Ok(bytes.to_vec())
    }

    /// Uploads one object through a short-lived presigned PUT URL.
    pub async fn put(&self, key: &str, content_type: &str, bytes: &[u8]) -> Result<()> {
        validate_key(key)?;
        let url = self.presign_put(key, Duration::from_secs(300))?;
        self.client
            .put(url)
            .header(reqwest::header::CONTENT_TYPE, content_type)
            .body(bytes.to_vec())
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|err| KnowledgeError::ObjectStore(err.to_string()))?;
        Ok(())
    }

    /// Deletes one object through a short-lived presigned DELETE URL.
    pub async fn delete(&self, key: &str) -> Result<()> {
        validate_key(key)?;
        let url = self.presign_at("DELETE", key, Duration::from_secs(300), Utc::now())?;
        self.client
            .delete(url)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|err| KnowledgeError::ObjectStore(err.to_string()))?;
        Ok(())
    }

    fn presign_at(
        &self,
        method: &str,
        key: &str,
        ttl: Duration,
        now: DateTime<Utc>,
    ) -> Result<String> {
        validate_key(key)?;
        let endpoint = Url::parse(&self.endpoint)
            .map_err(|err| KnowledgeError::ObjectStore(err.to_string()))?;
        let host = match endpoint.port() {
            Some(port) => format!("{}:{port}", endpoint.host_str().unwrap_or("localhost")),
            None => endpoint.host_str().unwrap_or("localhost").to_owned(),
        };
        let mut path = endpoint.path().trim_end_matches('/').to_owned();
        path.push('/');
        path.push_str(&encode_segment(&self.bucket));
        for segment in key.split('/') {
            path.push('/');
            path.push_str(&encode_segment(segment));
        }

        let date = now.format("%Y%m%dT%H%M%SZ").to_string();
        let short_date = now.format("%Y%m%d").to_string();
        let scope = format!("{short_date}/{}/{SERVICE}/aws4_request", self.region);
        let credential = format!("{}/{scope}", self.access_key);
        let expires = ttl.as_secs().clamp(1, 604_800).to_string();
        let mut params = [
            ("X-Amz-Algorithm", ALGORITHM.to_owned()),
            ("X-Amz-Credential", credential),
            ("X-Amz-Date", date.clone()),
            ("X-Amz-Expires", expires),
            ("X-Amz-SignedHeaders", "host".to_owned()),
        ];
        params.sort_by(|a, b| a.0.cmp(b.0));
        let canonical_query = params
            .iter()
            .map(|(k, v)| format!("{}={}", encode_segment(k), encode_segment(v)))
            .collect::<Vec<_>>()
            .join("&");

        let canonical_request =
            format!("{method}\n{path}\n{canonical_query}\nhost:{host}\n\nhost\nUNSIGNED-PAYLOAD");
        let request_hash = hex::encode(Sha256::digest(canonical_request.as_bytes()));
        let string_to_sign = format!("{ALGORITHM}\n{date}\n{scope}\n{request_hash}");
        let signing_key = signing_key(&self.secret_key, &short_date, &self.region);
        let signature = hex::encode(hmac(&signing_key, string_to_sign.as_bytes()));
        let mut url = format!("{}{path}?{canonical_query}", self.endpoint);
        url.push_str("&X-Amz-Signature=");
        url.push_str(&signature);
        Ok(url)
    }
}

fn nonempty(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn validate_key(key: &str) -> Result<()> {
    if key.is_empty()
        || key.starts_with('/')
        || key
            .split('/')
            .any(|part| part.is_empty() || part == ".." || part == ".")
    {
        return Err(KnowledgeError::ObjectStore(
            "object key must be a non-empty relative path".to_owned(),
        ));
    }
    Ok(())
}

fn encode_segment(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn hmac(key: &[u8], message: &[u8]) -> Vec<u8> {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC accepts arbitrary key length");
    mac.update(message);
    mac.finalize().into_bytes().to_vec()
}

fn signing_key(secret: &str, date: &str, region: &str) -> Vec<u8> {
    let date_key = hmac(format!("AWS4{secret}").as_bytes(), date.as_bytes());
    let region_key = hmac(&date_key, region.as_bytes());
    let service_key = hmac(&region_key, SERVICE.as_bytes());
    hmac(&service_key, b"aws4_request")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> S3Store {
        S3Store::new(
            "http://localhost:9000",
            "lanting",
            "us-east-1",
            "lanting",
            "lanting_dev_changeme",
        )
    }

    #[test]
    fn presigned_put_and_get_have_valid_sigv4_shape() {
        let now = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        let store = store();
        let put = store
            .presign_at(
                "PUT",
                "tenant/space/file name.pdf",
                Duration::from_secs(900),
                now,
            )
            .unwrap();
        let get = store
            .presign_at(
                "GET",
                "tenant/space/file name.pdf",
                Duration::from_secs(900),
                now,
            )
            .unwrap();

        assert!(put.starts_with("http://localhost:9000/lanting/tenant/space/file%20name.pdf?"));
        assert!(put.contains("X-Amz-Algorithm=AWS4-HMAC-SHA256"));
        assert!(
            put.contains("X-Amz-Credential=lanting%2F20231114%2Fus-east-1%2Fs3%2Faws4_request")
        );
        assert!(put.contains("X-Amz-Expires=900"));
        assert_eq!(put.rsplit('=').next().unwrap().len(), 64);
        assert_ne!(put, get);
    }

    #[test]
    fn object_keys_cannot_escape_the_bucket_prefix() {
        let store = store();
        assert!(
            store
                .presign_get("../secret", Duration::from_secs(60))
                .is_err()
        );
        assert!(
            store
                .presign_get("/absolute", Duration::from_secs(60))
                .is_err()
        );
    }
}
