//! Per-user token-bucket rate limiting for the gateway.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lanting_types::UserId;

/// Sustained requests per second allowed for one user.
pub const ENV_RATE_LIMIT_RPS: &str = "LANTING_RATE_LIMIT_RPS";
/// Burst capacity allowed for one user.
pub const ENV_RATE_LIMIT_BURST: &str = "LANTING_RATE_LIMIT_BURST";
/// Default sustained rate.
pub const DEFAULT_RATE_LIMIT_RPS: f64 = 50.0;
/// Default burst capacity.
pub const DEFAULT_RATE_LIMIT_BURST: f64 = 100.0;

#[derive(Clone, Copy, Debug)]
struct Bucket {
    tokens: f64,
    updated_at: Instant,
}

/// In-process per-user token buckets.
///
/// A multi-replica deployment can front this with a shared Redis limiter; the
/// local bucket still protects each process and keeps tests dependency-free.
#[derive(Clone, Debug)]
pub struct RateLimiter {
    rate_per_second: f64,
    burst: f64,
    buckets: Arc<Mutex<HashMap<UserId, Bucket>>>,
}

impl RateLimiter {
    /// Builds a limiter with explicit sustained rate and burst capacity.
    pub fn new(rate_per_second: f64, burst: f64) -> Self {
        Self {
            rate_per_second: if rate_per_second.is_finite() && rate_per_second > 0.0 {
                rate_per_second
            } else {
                DEFAULT_RATE_LIMIT_RPS
            },
            burst: if burst.is_finite() && burst >= 1.0 {
                burst
            } else {
                DEFAULT_RATE_LIMIT_BURST
            },
            buckets: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Reads `LANTING_RATE_LIMIT_RPS` and `LANTING_RATE_LIMIT_BURST`.
    pub fn from_env() -> Self {
        Self::from_lookup(|key| std::env::var(key).ok())
    }

    fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Self {
        let parse = |key: &str, default: f64| {
            lookup(key)
                .and_then(|raw| raw.trim().parse::<f64>().ok())
                .filter(|value| value.is_finite() && *value > 0.0)
                .unwrap_or(default)
        };
        Self::new(
            parse(ENV_RATE_LIMIT_RPS, DEFAULT_RATE_LIMIT_RPS),
            parse(ENV_RATE_LIMIT_BURST, DEFAULT_RATE_LIMIT_BURST),
        )
    }

    /// Consumes one request token for `user_id`, returning the retry delay when
    /// the bucket is empty.
    pub fn check(&self, user_id: UserId) -> Result<(), Duration> {
        self.check_at(user_id, Instant::now())
    }

    fn check_at(&self, user_id: UserId, now: Instant) -> Result<(), Duration> {
        let Ok(mut buckets) = self.buckets.lock() else {
            return Ok(());
        };
        let bucket = buckets.entry(user_id).or_insert(Bucket {
            tokens: self.burst,
            updated_at: now,
        });
        let elapsed = now
            .saturating_duration_since(bucket.updated_at)
            .as_secs_f64();
        bucket.tokens = (bucket.tokens + elapsed * self.rate_per_second).min(self.burst);
        bucket.updated_at = now;

        if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            Ok(())
        } else {
            let wait = (1.0 - bucket.tokens) / self.rate_per_second;
            Err(Duration::from_secs_f64(wait))
        }
    }
}

impl Default for RateLimiter {
    fn default() -> Self {
        Self::new(DEFAULT_RATE_LIMIT_RPS, DEFAULT_RATE_LIMIT_BURST)
    }
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;

    #[test]
    fn a_bucket_allows_the_burst_then_refills() {
        let limiter = RateLimiter::new(2.0, 2.0);
        let user = UserId::new(Uuid::from_u128(1));
        let t0 = Instant::now();

        assert!(limiter.check_at(user, t0).is_ok());
        assert!(limiter.check_at(user, t0).is_ok());
        let wait = limiter.check_at(user, t0).unwrap_err();
        assert!(wait >= Duration::from_millis(450));
        assert!(limiter.check_at(user, t0 + Duration::from_secs(1)).is_ok());
    }

    #[test]
    fn buckets_are_isolated_per_user() {
        let limiter = RateLimiter::new(1.0, 1.0);
        let first = UserId::new(Uuid::from_u128(1));
        let second = UserId::new(Uuid::from_u128(2));
        let now = Instant::now();

        assert!(limiter.check_at(first, now).is_ok());
        assert!(limiter.check_at(first, now).is_err());
        assert!(limiter.check_at(second, now).is_ok());
    }
}
