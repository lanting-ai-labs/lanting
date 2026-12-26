//! Cancellation markers.
//!
//! Cancelling a run is cooperative: the gateway records a marker and the
//! executor checks it at every step of the stream. Two places are consulted so
//! the marker works in both deployment shapes:
//!
//! * an in-process set, which covers a gateway and a worker sharing a process
//!   (and keeps the tests free of Redis);
//! * the Redis key `run:{run_id}:cancel`, which carries the marker from the
//!   gateway to a worker running in another process.
//!
//! The in-process set is a `Mutex<HashSet<RunId>>`: the workspace's offline
//! dependency set has no `dashmap`, and the critical section is a single set
//! insert/lookup, so a `Mutex` is the right tool anyway.
//!
//! The executor polls the check once per stream step, so the Redis lookup is
//! throttled to one round trip per [`CANCEL_POLL_INTERVAL`] per run: a fast
//! stream must not turn into one `EXISTS` per delta. The in-process set is
//! still consulted on every call, so a marker set in this process is seen
//! immediately.
//!
//! Both sides of the marker are released once the run reaches a terminal state
//! (`CancelCheck::clear`), so a long-lived worker does not accumulate one entry
//! per run it ever cancelled.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use lanting_types::RunId;

/// How long the Redis cancellation marker lives.
pub const CANCEL_MARKER_TTL: Duration = Duration::from_secs(3_600);

/// How often the out-of-process marker of one run is polled.
///
/// The executor asks at every step of the stream; without this window a fast
/// stream would cost one Redis round trip per delta.
pub const CANCEL_POLL_INTERVAL: Duration = Duration::from_millis(500);

/// The Redis key recording that a run was cancelled.
pub fn cancel_key(run_id: RunId) -> String {
    format!("run:{run_id}:cancel")
}

/// The Redis channel carrying the events of a run.
pub fn event_channel(run_id: RunId) -> String {
    format!("run:{run_id}")
}

/// Whether a run has been asked to stop.
#[async_trait]
pub trait CancelCheck: Send + Sync {
    /// Returns `true` once a cancellation marker exists for `run_id`.
    async fn is_cancelled(&self, run_id: RunId) -> bool;

    /// Releases the markers kept for `run_id`.
    ///
    /// The executor calls this once a run reached a terminal state — completed,
    /// failed or cancelled — so the bookkeeping does not grow with every run a
    /// process ever executed. The default implementation does nothing, which is
    /// what a check without per-run state wants.
    async fn clear(&self, _run_id: RunId) {}
}

/// The out-of-process marker store (Redis in production).
///
/// Kept behind a trait so the throttling in [`CancelRegistry`] can be tested
/// against a counting fake without a Redis server.
#[async_trait]
trait MarkerStore: Send + Sync {
    /// Writes the marker of `run_id`.
    async fn mark(&self, run_id: RunId);
    /// Whether the marker of `run_id` exists.
    async fn is_marked(&self, run_id: RunId) -> bool;
    /// Deletes the marker of `run_id`.
    async fn clear(&self, run_id: RunId);
}

/// [`MarkerStore`] backed by the Redis key `run:{run_id}:cancel`.
struct RedisMarkers {
    client: redis::Client,
}

#[async_trait]
impl MarkerStore for RedisMarkers {
    async fn mark(&self, run_id: RunId) {
        match self.client.get_multiplexed_async_connection().await {
            Ok(mut conn) => {
                let result: redis::RedisResult<String> = redis::cmd("SET")
                    .arg(cancel_key(run_id))
                    .arg("1")
                    .arg("EX")
                    .arg(CANCEL_MARKER_TTL.as_secs())
                    .query_async(&mut conn)
                    .await;
                if let Err(err) = result {
                    tracing::warn!(run_id = %run_id, error = %err, "could not write the cancellation marker to Redis");
                }
            }
            Err(err) => {
                tracing::warn!(run_id = %run_id, error = %err, "could not reach Redis to write the cancellation marker");
            }
        }
    }

    async fn is_marked(&self, run_id: RunId) -> bool {
        let mut conn = match self.client.get_multiplexed_async_connection().await {
            Ok(conn) => conn,
            Err(err) => {
                tracing::warn!(run_id = %run_id, error = %err, "could not reach Redis to read the cancellation marker");
                return false;
            }
        };

        match redis::cmd("EXISTS")
            .arg(cancel_key(run_id))
            .query_async::<i64>(&mut conn)
            .await
        {
            Ok(count) => count > 0,
            Err(err) => {
                tracing::warn!(run_id = %run_id, error = %err, "could not read the cancellation marker from Redis");
                false
            }
        }
    }

    async fn clear(&self, run_id: RunId) {
        match self.client.get_multiplexed_async_connection().await {
            Ok(mut conn) => {
                let result: redis::RedisResult<i64> = redis::cmd("DEL")
                    .arg(cancel_key(run_id))
                    .query_async(&mut conn)
                    .await;
                if let Err(err) = result {
                    tracing::warn!(run_id = %run_id, error = %err, "could not delete the cancellation marker from Redis");
                }
            }
            Err(err) => {
                tracing::warn!(run_id = %run_id, error = %err, "could not reach Redis to delete the cancellation marker");
            }
        }
    }
}

/// In-process markers plus, when configured, the out-of-process key.
pub struct CancelRegistry {
    local: Mutex<HashSet<RunId>>,
    remote: Option<Arc<dyn MarkerStore>>,
    /// When the remote marker of each run was last polled, so one stream does
    /// not pay a round trip per delta.
    polled: Mutex<HashMap<RunId, Instant>>,
    poll_interval: Duration,
}

impl CancelRegistry {
    /// Creates a registry that consults `redis` when given.
    pub fn new(redis: Option<redis::Client>) -> Self {
        let remote = redis.map(|client| Arc::new(RedisMarkers { client }) as Arc<dyn MarkerStore>);
        Self::build(remote, CANCEL_POLL_INTERVAL)
    }

    /// Creates a registry backed only by the in-process set.
    pub fn memory() -> Self {
        Self::build(None, CANCEL_POLL_INTERVAL)
    }

    fn build(remote: Option<Arc<dyn MarkerStore>>, poll_interval: Duration) -> Self {
        Self {
            local: Mutex::new(HashSet::new()),
            remote,
            polled: Mutex::new(HashMap::new()),
            poll_interval,
        }
    }

    /// Creates a registry over a scripted remote store (tests only).
    #[cfg(test)]
    fn with_remote(remote: Arc<dyn MarkerStore>, poll_interval: Duration) -> Self {
        Self::build(Some(remote), poll_interval)
    }

    /// Records the marker in the in-process set only.
    pub fn mark_local(&self, run_id: RunId) {
        if let Ok(mut local) = self.local.lock() {
            local.insert(run_id);
        }
    }

    /// Records a cancellation marker, in-process and (when configured) in
    /// Redis.
    ///
    /// Failing to reach Redis is logged, not returned: the marker is best
    /// effort and `POST /runs/{id}/cancel` stays idempotent.
    pub async fn mark(&self, run_id: RunId) {
        self.mark_local(run_id);

        if let Some(remote) = &self.remote {
            remote.mark(run_id).await;
        }
    }

    /// Drops the in-process marker (the Redis key expires on its own).
    pub fn clear_local(&self, run_id: RunId) {
        if let Ok(mut local) = self.local.lock() {
            local.remove(&run_id);
        }
    }

    /// Whether the in-process marker is set.
    pub fn is_marked_locally(&self, run_id: RunId) -> bool {
        self.local
            .lock()
            .map(|local| local.contains(&run_id))
            .unwrap_or(false)
    }

    /// Whether `run_id` is due for a remote poll, recording the poll when it
    /// is.
    ///
    /// A poisoned lock means the throttle cannot be trusted, so the poll is
    /// allowed rather than guessed away.
    fn take_poll_slot(&self, run_id: RunId) -> bool {
        let Ok(mut polled) = self.polled.lock() else {
            return true;
        };
        let now = Instant::now();
        match polled.get(&run_id) {
            Some(last) if now.saturating_duration_since(*last) < self.poll_interval => false,
            _ => {
                polled.insert(run_id, now);
                true
            }
        }
    }

    /// Whether the registry still keeps any state for `run_id` (tests only).
    #[cfg(test)]
    pub(crate) fn tracks(&self, run_id: RunId) -> bool {
        let local = self
            .local
            .lock()
            .map(|local| local.contains(&run_id))
            .unwrap_or(false);
        let polled = self
            .polled
            .lock()
            .map(|polled| polled.contains_key(&run_id))
            .unwrap_or(false);
        local || polled
    }
}

impl std::fmt::Debug for CancelRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CancelRegistry")
            .field("redis", &self.remote.is_some())
            .finish()
    }
}

#[async_trait]
impl CancelCheck for CancelRegistry {
    async fn is_cancelled(&self, run_id: RunId) -> bool {
        if self.is_marked_locally(run_id) {
            return true;
        }

        let Some(remote) = &self.remote else {
            return false;
        };
        if !self.take_poll_slot(run_id) {
            return false;
        }

        if remote.is_marked(run_id).await {
            // Cache the hit in-process so the rest of the stream stays free.
            self.mark_local(run_id);
            return true;
        }
        false
    }

    async fn clear(&self, run_id: RunId) {
        self.clear_local(run_id);
        if let Ok(mut polled) = self.polled.lock() {
            polled.remove(&run_id);
        }
        if let Some(remote) = &self.remote {
            remote.clear(run_id).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use super::*;
    use uuid::Uuid;

    fn run_id(n: u128) -> RunId {
        RunId::new(Uuid::from_u128(n))
    }

    /// A scripted [`MarkerStore`] that counts every round trip.
    #[derive(Default)]
    struct CountingMarkers {
        marked: AtomicUsize,
        checks: AtomicUsize,
        cleared: AtomicUsize,
        cancelled: AtomicBool,
    }

    impl CountingMarkers {
        fn marked(&self) -> usize {
            self.marked.load(Ordering::SeqCst)
        }

        fn checks(&self) -> usize {
            self.checks.load(Ordering::SeqCst)
        }

        fn cleared(&self) -> usize {
            self.cleared.load(Ordering::SeqCst)
        }

        /// Makes every later read report a cancellation.
        fn cancel(&self) {
            self.cancelled.store(true, Ordering::SeqCst);
        }
    }

    #[async_trait]
    impl MarkerStore for CountingMarkers {
        async fn mark(&self, _run_id: RunId) {
            self.marked.fetch_add(1, Ordering::SeqCst);
        }

        async fn is_marked(&self, _run_id: RunId) -> bool {
            self.checks.fetch_add(1, Ordering::SeqCst);
            self.cancelled.load(Ordering::SeqCst)
        }

        async fn clear(&self, _run_id: RunId) {
            self.cleared.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn redis_keys_are_named_after_the_run() {
        let id = run_id(7);
        assert_eq!(cancel_key(id), format!("run:{id}:cancel"));
        assert_eq!(event_channel(id), format!("run:{id}"));
    }

    #[tokio::test]
    async fn a_marked_run_is_cancelled() {
        let registry = CancelRegistry::memory();
        let id = run_id(1);

        assert!(!registry.is_cancelled(id).await);
        registry.mark(id).await;
        assert!(registry.is_cancelled(id).await);
        // Marking is idempotent and per run.
        registry.mark(id).await;
        assert!(registry.is_cancelled(id).await);
        assert!(!registry.is_cancelled(run_id(2)).await);
    }

    #[tokio::test]
    async fn clearing_the_local_marker_resets_the_check() {
        let registry = CancelRegistry::memory();
        let id = run_id(3);

        registry.mark_local(id);
        assert!(registry.is_marked_locally(id));
        registry.clear_local(id);
        assert!(!registry.is_cancelled(id).await);
    }

    #[tokio::test]
    async fn a_fast_stream_polls_the_remote_marker_once_per_interval() {
        let remote = Arc::new(CountingMarkers::default());
        let registry = CancelRegistry::with_remote(remote.clone(), CANCEL_POLL_INTERVAL);
        let id = run_id(4);

        // Every step of a fast stream asks; only the first one reaches Redis.
        for _ in 0..50 {
            assert!(!registry.is_cancelled(id).await);
        }
        assert_eq!(remote.checks(), 1);

        // The window is per run, so another run gets its own poll.
        assert!(!registry.is_cancelled(run_id(5)).await);
        assert_eq!(remote.checks(), 2);
    }

    #[tokio::test]
    async fn the_remote_marker_is_seen_once_the_interval_elapsed() {
        let remote = Arc::new(CountingMarkers::default());
        let registry = CancelRegistry::with_remote(remote.clone(), Duration::from_millis(10));
        let id = run_id(6);

        assert!(!registry.is_cancelled(id).await);
        assert_eq!(remote.checks(), 1);

        remote.cancel();
        // Still inside the window: the cached "not cancelled" stands.
        assert!(!registry.is_cancelled(id).await);
        assert_eq!(remote.checks(), 1);

        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(registry.is_cancelled(id).await);
        assert_eq!(remote.checks(), 2);

        // The hit is cached in-process: later checks cost nothing.
        assert!(registry.is_cancelled(id).await);
        assert_eq!(remote.checks(), 2);
        assert!(registry.is_marked_locally(id));
    }

    #[tokio::test]
    async fn clearing_releases_both_the_local_and_the_remote_marker() {
        let remote = Arc::new(CountingMarkers::default());
        let registry = CancelRegistry::with_remote(remote.clone(), CANCEL_POLL_INTERVAL);
        let id = run_id(7);

        registry.mark(id).await;
        assert_eq!(remote.marked(), 1);
        assert!(registry.is_cancelled(id).await);
        assert!(registry.tracks(id));

        registry.clear(id).await;

        assert_eq!(remote.cleared(), 1);
        assert!(!registry.is_marked_locally(id));
        assert!(!registry.tracks(id));
        // The Redis key is gone too, so the next check reads a clean marker.
        assert!(!registry.is_cancelled(id).await);
        assert_eq!(remote.checks(), 1);
    }
}
