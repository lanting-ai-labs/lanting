//! [`ComputerManager`]: lifecycle, quota and lease reaping.
//!
//! The manager is the only place that moves a computer through the state
//! machine. Every method is async and takes the caller's `tenant_id`, so the
//! store can open a tenant transaction per call; nothing here caches rows.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use chrono::{DateTime, Duration, Utc};
use lanting_store::{ComputerId, ComputerRow, ComputerState};
use lanting_types::{SpaceId, TenantId, UserId};
use uuid::Uuid;

use crate::error::ComputerError;
use crate::persistence::{ComputerStore, NewComputer};
use crate::runtime::{ComputerRuntime, Handle, Spec};
use crate::state::transition;

/// Environment variable holding the per-space computer limit.
pub const ENV_MAX_COMPUTERS_PER_SPACE: &str = "LANTING_MAX_COMPUTERS_PER_SPACE";
/// Default per-space computer limit.
pub const DEFAULT_MAX_COMPUTERS_PER_SPACE: usize = 2;

/// Default container image of a remote computer.
pub const DEFAULT_IMAGE: &str = "lanting-computer:dev";
/// Default display name when `POST /computers` omits `name`.
pub const DEFAULT_NAME: &str = "computer";
/// Default CPU limit in whole cores.
pub const DEFAULT_CPU_LIMIT: i32 = 2;
/// Default memory limit in MiB.
pub const DEFAULT_MEMORY_MB: i32 = 2048;
/// Default lease duration of a computer (24 h).
pub const DEFAULT_TTL: Duration = Duration::hours(24);
/// Default idle timeout before an idle computer is suspended (30 min).
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::minutes(30);

/// Reads `LANTING_MAX_COMPUTERS_PER_SPACE` from the environment.
///
/// A missing, empty or unparsable value falls back to
/// [`DEFAULT_MAX_COMPUTERS_PER_SPACE`] with a warning instead of failing
/// startup. `0` is not a useful limit and is treated as invalid.
pub fn max_computers_per_space_from_env() -> usize {
    max_computers_per_space_from_lookup(|key| std::env::var(key).ok())
}

fn max_computers_per_space_from_lookup(lookup: impl Fn(&str) -> Option<String>) -> usize {
    match lookup(ENV_MAX_COMPUTERS_PER_SPACE)
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
    {
        Some(raw) => match raw.parse::<usize>() {
            Ok(limit) if limit > 0 => limit,
            _ => {
                tracing::warn!(
                    value = %raw,
                    default = DEFAULT_MAX_COMPUTERS_PER_SPACE,
                    "ignoring an invalid {ENV_MAX_COMPUTERS_PER_SPACE}; using the default limit"
                );
                DEFAULT_MAX_COMPUTERS_PER_SPACE
            }
        },
        None => DEFAULT_MAX_COMPUTERS_PER_SPACE,
    }
}

/// Fields of `POST /computers` after the handler applied the defaults.
#[derive(Clone, PartialEq, Eq)]
pub struct CreateComputer {
    /// Human readable name.
    pub name: String,
    /// Container image.
    pub image: String,
    /// CPU limit in whole cores.
    pub cpu_limit: i32,
    /// Memory limit in MiB.
    pub memory_mb: i32,
    /// Non-secret environment variables exposed to the workload.
    pub env_vars: BTreeMap<String, String>,
    /// Optional per-computer egress host allowlist.
    pub allowed_hosts: Vec<String>,
    /// Secrets available only to the egress proxy for placeholder substitution.
    pub network_secrets: Vec<String>,
    /// Personal WireGuard configuration applied by a dedicated egress sidecar.
    pub vpn_config: Option<String>,
}

impl fmt::Debug for CreateComputer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CreateComputer")
            .field("name", &self.name)
            .field("image", &self.image)
            .field("cpu_limit", &self.cpu_limit)
            .field("memory_mb", &self.memory_mb)
            .field("env_var_names", &self.env_vars.keys().collect::<Vec<_>>())
            .field("allowed_hosts", &self.allowed_hosts)
            .field("network_secrets", &self.network_secrets)
            .field("vpn_configured", &self.vpn_config.is_some())
            .finish()
    }
}

impl Default for CreateComputer {
    fn default() -> Self {
        Self {
            name: DEFAULT_NAME.to_owned(),
            image: DEFAULT_IMAGE.to_owned(),
            cpu_limit: DEFAULT_CPU_LIMIT,
            memory_mb: DEFAULT_MEMORY_MB,
            env_vars: BTreeMap::new(),
            allowed_hosts: Vec::new(),
            network_secrets: Vec::new(),
            vpn_config: None,
        }
    }
}

/// Lifecycle, quota and lease management of remote computers.
pub struct ComputerManager {
    store: Arc<dyn ComputerStore>,
    runtime: Arc<dyn ComputerRuntime>,
    max_per_space: usize,
    ttl: Duration,
    idle_timeout: Duration,
}

impl ComputerManager {
    /// Builds a manager with the default quota, lease and idle timeout.
    pub fn new(store: Arc<dyn ComputerStore>, runtime: Arc<dyn ComputerRuntime>) -> Self {
        Self {
            store,
            runtime,
            max_per_space: DEFAULT_MAX_COMPUTERS_PER_SPACE,
            ttl: DEFAULT_TTL,
            idle_timeout: DEFAULT_IDLE_TIMEOUT,
        }
    }

    /// Sets the per-space quota (`LANTING_MAX_COMPUTERS_PER_SPACE`).
    pub fn with_quota(mut self, max_per_space: usize) -> Self {
        self.max_per_space = max_per_space;
        self
    }

    /// Sets the lease duration used for `expires_at` on create.
    pub fn with_ttl(mut self, ttl: Duration) -> Self {
        self.ttl = ttl;
        self
    }

    /// Sets how long a computer may stay `idle` before the reaper suspends it.
    pub fn with_idle_timeout(mut self, idle_timeout: Duration) -> Self {
        self.idle_timeout = idle_timeout;
        self
    }

    /// Creates a computer: quota check, insert, start, transition to `ready`.
    ///
    /// A runtime failure marks the row `destroyed` (the volume is kept) and
    /// returns the runtime error, so a half-created computer never stays in
    /// `provisioning` forever.
    pub async fn create(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        owner_user_id: UserId,
        input: CreateComputer,
        now: DateTime<Utc>,
    ) -> Result<ComputerRow, ComputerError> {
        if input.cpu_limit <= 0 || input.memory_mb <= 0 {
            return Err(ComputerError::InvalidSpec(
                "cpu_limit and memory_mb must be positive".to_owned(),
            ));
        }

        let active = self.store.count_active(tenant_id, space_id).await?;
        if active as usize >= self.max_per_space {
            return Err(ComputerError::QuotaExceeded {
                limit: self.max_per_space,
            });
        }

        let volume_key = format!("vol-{}", Uuid::new_v4());
        let row = self
            .store
            .insert(
                tenant_id,
                NewComputer {
                    space_id,
                    owner_user_id,
                    name: input.name,
                    image: input.image,
                    cpu_limit: input.cpu_limit,
                    memory_mb: input.memory_mb,
                    volume_key,
                    expires_at: Some(now + self.ttl),
                },
            )
            .await?;

        let spec = Spec {
            tenant_id,
            id: row.id.to_string(),
            name: row.name.clone(),
            image: row.image.clone(),
            cpu_limit: row.cpu_limit,
            memory_mb: row.memory_mb,
            volume_key: row.volume_key.clone(),
            env_vars: input.env_vars.clone(),
            allowed_hosts: input.allowed_hosts.clone(),
            network_secrets: input.network_secrets.clone(),
            vpn_config: input.vpn_config.clone(),
        };

        match self.runtime.start(&spec).await {
            Ok(_handle) => {
                let next = transition(row.state, ComputerState::Ready)?;
                self.store.update_state(tenant_id, row.id, next).await
            }
            Err(err) => {
                // Best effort: record the failure so the row does not linger
                // in `provisioning`; the volume is kept.
                let next = transition(row.state, ComputerState::Destroyed)?;
                let _ = self.store.update_state(tenant_id, row.id, next).await;
                Err(err)
            }
        }
    }

    /// Lists the live computers of one space (destroyed rows are hidden).
    pub async fn list(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<ComputerRow>, ComputerError> {
        let rows = self.store.list(tenant_id, space_id).await?;
        Ok(rows
            .into_iter()
            .filter(|row| row.state != ComputerState::Destroyed)
            .collect())
    }

    /// Loads one computer; a missing row is [`ComputerError::NotFound`].
    pub async fn get(
        &self,
        tenant_id: TenantId,
        id: ComputerId,
    ) -> Result<ComputerRow, ComputerError> {
        self.store
            .get(tenant_id, id)
            .await?
            .ok_or(ComputerError::NotFound(id))
    }

    /// Deletes a computer: stops the container keeping the volume and marks
    /// the row `destroyed`.
    ///
    /// Idempotent: deleting an already destroyed or unknown computer is `Ok`
    /// and does not touch the runtime a second time.
    pub async fn delete(&self, tenant_id: TenantId, id: ComputerId) -> Result<(), ComputerError> {
        let Some(row) = self.store.get(tenant_id, id).await? else {
            return Ok(());
        };
        if row.state == ComputerState::Destroyed {
            return Ok(());
        }

        let next = transition(row.state, ComputerState::Destroyed)?;
        // A suspended computer already has no container; only the row moves
        // to the terminal state.
        if row.state != ComputerState::Suspended {
            self.runtime
                .stop(&Handle::new(row.id.to_string()), true)
                .await?;
        }
        self.store.update_state(tenant_id, row.id, next).await?;

        Ok(())
    }

    /// Suspends a computer: stops the container keeping the volume.
    ///
    /// Suspending an already suspended computer is a no-op. Any other state
    /// that cannot reach `suspended` is refused by the state machine.
    pub async fn suspend(
        &self,
        tenant_id: TenantId,
        id: ComputerId,
    ) -> Result<ComputerRow, ComputerError> {
        let row = self.get(tenant_id, id).await?;
        if row.state == ComputerState::Suspended {
            return Ok(row);
        }

        let next = transition(row.state, ComputerState::Suspended)?;
        self.runtime
            .stop(&Handle::new(row.id.to_string()), true)
            .await?;
        self.store.update_state(tenant_id, row.id, next).await
    }

    /// Marks a ready computer `idle` (nobody is connected).
    pub async fn mark_idle(
        &self,
        tenant_id: TenantId,
        id: ComputerId,
    ) -> Result<ComputerRow, ComputerError> {
        let row = self.get(tenant_id, id).await?;
        if row.state == ComputerState::Idle {
            return Ok(row);
        }

        let next = transition(row.state, ComputerState::Idle)?;
        self.store.update_state(tenant_id, row.id, next).await
    }

    /// Reclaims expired and idle computers of one space.
    ///
    /// * a computer whose `expires_at <= now` is destroyed (a running
    ///   container is stopped and its volume kept);
    /// * an `idle` computer untouched for longer than the idle timeout is
    ///   suspended.
    ///
    /// Returns how many computers were reclaimed.
    pub async fn reap_expired(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        now: DateTime<Utc>,
    ) -> Result<usize, ComputerError> {
        let rows = self.store.list(tenant_id, space_id).await?;
        let mut reclaimed = 0;

        for row in rows {
            if row.state == ComputerState::Destroyed {
                continue;
            }

            let expired = row.expires_at.is_some_and(|expires_at| expires_at <= now);
            let idle = row.state == ComputerState::Idle
                && now.signed_duration_since(row.updated_at) >= self.idle_timeout;

            let (next, stop_runtime) = if expired {
                // A suspended computer has already been stopped; reaping it
                // only records the terminal state.
                (
                    ComputerState::Destroyed,
                    row.state != ComputerState::Suspended,
                )
            } else if idle {
                (ComputerState::Suspended, true)
            } else {
                continue;
            };

            let next = transition(row.state, next)?;
            if stop_runtime {
                self.runtime
                    .stop(&Handle::new(row.id.to_string()), true)
                    .await?;
            }
            self.store.update_state(tenant_id, row.id, next).await?;
            reclaimed += 1;
        }

        Ok(reclaimed)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use lanting_store::{ComputerRow, ComputerState};

    use super::*;
    use crate::memory::{MemoryRuntime, RuntimeCall};

    const TENANT: TenantId = TenantId::new(Uuid::from_u128(0x7e));
    const SPACE: SpaceId = SpaceId::new(Uuid::from_u128(0x5a));
    const USER: UserId = UserId::new(Uuid::from_u128(0x0e));

    fn t0() -> DateTime<Utc> {
        DateTime::from_timestamp(1_700_000_000, 0).unwrap()
    }

    #[derive(Default)]
    struct MemoryComputerStore {
        rows: Mutex<HashMap<ComputerId, ComputerRow>>,
    }

    impl MemoryComputerStore {
        fn row(&self, id: ComputerId) -> ComputerRow {
            self.rows
                .lock()
                .unwrap()
                .get(&id)
                .cloned()
                .expect("computer row must exist")
        }

        fn len(&self) -> usize {
            self.rows.lock().unwrap().len()
        }
    }

    #[async_trait::async_trait]
    impl ComputerStore for MemoryComputerStore {
        async fn insert(
            &self,
            tenant_id: TenantId,
            new: NewComputer,
        ) -> Result<ComputerRow, ComputerError> {
            let now = Utc::now();
            let id = ComputerId::new(Uuid::new_v4());
            let row = ComputerRow {
                id,
                tenant_id,
                space_id: new.space_id,
                owner_user_id: new.owner_user_id,
                name: new.name,
                image: new.image,
                state: ComputerState::Provisioning,
                cpu_limit: new.cpu_limit,
                memory_mb: new.memory_mb,
                volume_key: new.volume_key,
                expires_at: new.expires_at,
                created_at: now,
                updated_at: now,
            };
            self.rows.lock().unwrap().insert(id, row.clone());
            Ok(row)
        }

        async fn get(
            &self,
            tenant_id: TenantId,
            id: ComputerId,
        ) -> Result<Option<ComputerRow>, ComputerError> {
            Ok(self
                .rows
                .lock()
                .unwrap()
                .get(&id)
                .filter(|row| row.tenant_id == tenant_id)
                .cloned())
        }

        async fn list(
            &self,
            tenant_id: TenantId,
            space_id: SpaceId,
        ) -> Result<Vec<ComputerRow>, ComputerError> {
            Ok(self
                .rows
                .lock()
                .unwrap()
                .values()
                .filter(|row| {
                    row.tenant_id == tenant_id
                        && row.space_id == space_id
                        && row.state != ComputerState::Destroyed
                })
                .cloned()
                .collect())
        }

        async fn count_active(
            &self,
            tenant_id: TenantId,
            space_id: SpaceId,
        ) -> Result<i64, ComputerError> {
            Ok(self
                .rows
                .lock()
                .unwrap()
                .values()
                .filter(|row| {
                    row.tenant_id == tenant_id
                        && row.space_id == space_id
                        && row.state != ComputerState::Destroyed
                })
                .count() as i64)
        }

        async fn update_state(
            &self,
            tenant_id: TenantId,
            id: ComputerId,
            state: ComputerState,
        ) -> Result<ComputerRow, ComputerError> {
            let mut rows = self.rows.lock().unwrap();
            let row = rows.get_mut(&id).ok_or(ComputerError::NotFound(id))?;
            if row.tenant_id != tenant_id {
                return Err(ComputerError::NotFound(id));
            }
            row.state = state;
            row.updated_at = Utc::now();
            Ok(row.clone())
        }
    }

    fn manager(store: Arc<MemoryComputerStore>, runtime: Arc<MemoryRuntime>) -> ComputerManager {
        ComputerManager::new(store, runtime)
    }

    fn input() -> CreateComputer {
        CreateComputer::default()
    }

    #[tokio::test]
    async fn create_starts_the_runtime_and_becomes_ready() {
        let store = Arc::new(MemoryComputerStore::default());
        let runtime = Arc::new(MemoryRuntime::new());
        let manager = manager(store.clone(), runtime.clone());

        let row = manager
            .create(TENANT, SPACE, USER, input(), t0())
            .await
            .expect("create should succeed");

        assert_eq!(row.state, ComputerState::Ready);
        assert_eq!(row.image, DEFAULT_IMAGE);
        assert_eq!(row.cpu_limit, DEFAULT_CPU_LIMIT);
        assert_eq!(row.memory_mb, DEFAULT_MEMORY_MB);
        assert!(row.volume_key.starts_with("vol-"));
        assert_eq!(row.expires_at, Some(t0() + DEFAULT_TTL));
        assert_eq!(store.len(), 1);
        assert_eq!(runtime.starts(), 1);
        assert_eq!(
            runtime.calls()[0],
            RuntimeCall::Start {
                id: row.id.to_string(),
                image: DEFAULT_IMAGE.to_owned(),
                cpu_limit: DEFAULT_CPU_LIMIT,
                memory_mb: DEFAULT_MEMORY_MB,
                volume_key: row.volume_key.clone(),
            }
        );
    }

    #[tokio::test]
    async fn create_is_rejected_when_the_space_quota_is_full() {
        let store = Arc::new(MemoryComputerStore::default());
        let runtime = Arc::new(MemoryRuntime::new());
        let manager = manager(store.clone(), runtime.clone()).with_quota(2);

        for _ in 0..2 {
            manager
                .create(TENANT, SPACE, USER, input(), t0())
                .await
                .expect("within quota");
        }

        let err = manager
            .create(TENANT, SPACE, USER, input(), t0())
            .await
            .expect_err("third computer must be refused");
        assert!(matches!(err, ComputerError::QuotaExceeded { limit: 2 }));
        assert_eq!(runtime.starts(), 2);
        assert_eq!(store.len(), 2);
    }

    #[tokio::test]
    async fn create_rejects_a_non_positive_spec() {
        let store = Arc::new(MemoryComputerStore::default());
        let runtime = Arc::new(MemoryRuntime::new());
        let manager = manager(store.clone(), runtime.clone());

        let err = manager
            .create(
                TENANT,
                SPACE,
                USER,
                CreateComputer {
                    cpu_limit: 0,
                    ..input()
                },
                t0(),
            )
            .await
            .expect_err("zero cpu must be refused");
        assert!(matches!(err, ComputerError::InvalidSpec(_)));
        assert_eq!(store.len(), 0);
    }

    #[tokio::test]
    async fn delete_stops_the_runtime_and_keeps_the_volume() {
        let store = Arc::new(MemoryComputerStore::default());
        let runtime = Arc::new(MemoryRuntime::new());
        let manager = manager(store.clone(), runtime.clone());

        let row = manager
            .create(TENANT, SPACE, USER, input(), t0())
            .await
            .unwrap();
        manager.delete(TENANT, row.id).await.unwrap();

        let stored = store.row(row.id);
        assert_eq!(stored.state, ComputerState::Destroyed);
        assert_eq!(stored.volume_key, row.volume_key);
        assert_eq!(
            runtime.calls().last(),
            Some(&RuntimeCall::Stop {
                handle: row.id.to_string(),
                keep_volume: true,
            })
        );
    }

    #[tokio::test]
    async fn delete_is_idempotent() {
        let store = Arc::new(MemoryComputerStore::default());
        let runtime = Arc::new(MemoryRuntime::new());
        let manager = manager(store.clone(), runtime.clone());

        let row = manager
            .create(TENANT, SPACE, USER, input(), t0())
            .await
            .unwrap();
        manager.delete(TENANT, row.id).await.unwrap();
        manager.delete(TENANT, row.id).await.unwrap();

        assert_eq!(store.row(row.id).state, ComputerState::Destroyed);
        assert_eq!(runtime.stops(), 1, "a repeated delete must not stop twice");
    }

    #[tokio::test]
    async fn delete_of_an_unknown_computer_is_a_no_op() {
        let store = Arc::new(MemoryComputerStore::default());
        let runtime = Arc::new(MemoryRuntime::new());
        let manager = manager(store.clone(), runtime.clone());

        let unknown = ComputerId::new(Uuid::from_u128(0xdead));
        manager.delete(TENANT, unknown).await.unwrap();
        assert_eq!(runtime.stops(), 0);
    }

    #[tokio::test]
    async fn suspend_stops_the_runtime_and_marks_suspended() {
        let store = Arc::new(MemoryComputerStore::default());
        let runtime = Arc::new(MemoryRuntime::new());
        let manager = manager(store.clone(), runtime.clone());

        let row = manager
            .create(TENANT, SPACE, USER, input(), t0())
            .await
            .unwrap();
        let suspended = manager.suspend(TENANT, row.id).await.unwrap();

        assert_eq!(suspended.state, ComputerState::Suspended);
        assert_eq!(suspended.volume_key, row.volume_key);
        assert_eq!(
            runtime.calls().last(),
            Some(&RuntimeCall::Stop {
                handle: row.id.to_string(),
                keep_volume: true,
            })
        );

        // Suspending twice is a no-op, not an illegal transition.
        let again = manager.suspend(TENANT, row.id).await.unwrap();
        assert_eq!(again.state, ComputerState::Suspended);
        assert_eq!(runtime.stops(), 1);
    }

    #[tokio::test]
    async fn deleting_a_suspended_computer_does_not_stop_it_twice() {
        let store = Arc::new(MemoryComputerStore::default());
        let runtime = Arc::new(MemoryRuntime::new());
        let manager = manager(store.clone(), runtime.clone());

        let row = manager
            .create(TENANT, SPACE, USER, input(), t0())
            .await
            .unwrap();
        manager.suspend(TENANT, row.id).await.unwrap();
        manager.delete(TENANT, row.id).await.unwrap();

        assert_eq!(store.row(row.id).state, ComputerState::Destroyed);
        assert_eq!(
            runtime.stops(),
            1,
            "suspended containers are already stopped"
        );
    }

    #[tokio::test]
    async fn reap_expired_destroys_expired_computers() {
        let store = Arc::new(MemoryComputerStore::default());
        let runtime = Arc::new(MemoryRuntime::new());
        let manager = manager(store.clone(), runtime.clone()).with_ttl(Duration::hours(1));

        let row = manager
            .create(TENANT, SPACE, USER, input(), t0())
            .await
            .unwrap();
        assert_eq!(row.state, ComputerState::Ready);

        // Before the lease deadline nothing is reclaimed.
        let reclaimed = manager
            .reap_expired(TENANT, SPACE, t0() + Duration::minutes(30))
            .await
            .unwrap();
        assert_eq!(reclaimed, 0);
        assert_eq!(store.row(row.id).state, ComputerState::Ready);

        let reclaimed = manager
            .reap_expired(TENANT, SPACE, t0() + Duration::hours(2))
            .await
            .unwrap();
        assert_eq!(reclaimed, 1);
        assert_eq!(store.row(row.id).state, ComputerState::Destroyed);
        assert_eq!(store.row(row.id).volume_key, row.volume_key);
        assert_eq!(runtime.stops(), 1);

        // A second reap finds nothing left to do.
        let reclaimed = manager
            .reap_expired(TENANT, SPACE, t0() + Duration::hours(3))
            .await
            .unwrap();
        assert_eq!(reclaimed, 0);
        assert_eq!(runtime.stops(), 1);
    }

    #[tokio::test]
    async fn reap_expired_destroys_expired_suspended_computers_without_stopping_twice() {
        let store = Arc::new(MemoryComputerStore::default());
        let runtime = Arc::new(MemoryRuntime::new());
        let manager = manager(store.clone(), runtime.clone()).with_ttl(Duration::hours(1));

        let row = manager
            .create(TENANT, SPACE, USER, input(), t0())
            .await
            .unwrap();
        manager.suspend(TENANT, row.id).await.unwrap();

        let reclaimed = manager
            .reap_expired(TENANT, SPACE, t0() + Duration::hours(2))
            .await
            .unwrap();
        assert_eq!(reclaimed, 1);
        assert_eq!(store.row(row.id).state, ComputerState::Destroyed);
        assert_eq!(store.row(row.id).volume_key, row.volume_key);
        assert_eq!(
            runtime.stops(),
            1,
            "the reaper must not stop an already suspended container"
        );
    }

    #[tokio::test]
    async fn reap_suspends_idle_computers() {
        let store = Arc::new(MemoryComputerStore::default());
        let runtime = Arc::new(MemoryRuntime::new());
        let manager =
            manager(store.clone(), runtime.clone()).with_idle_timeout(Duration::minutes(30));

        let row = manager
            .create(TENANT, SPACE, USER, input(), Utc::now())
            .await
            .unwrap();
        manager.mark_idle(TENANT, row.id).await.unwrap();

        // `updated_at` was stamped by the in-memory store with the wall clock,
        // so reap one hour later: past the 30 min idle timeout, well inside
        // the 24 h lease.
        let now = Utc::now() + Duration::hours(1);
        let reclaimed = manager.reap_expired(TENANT, SPACE, now).await.unwrap();
        assert_eq!(reclaimed, 1);
        assert_eq!(store.row(row.id).state, ComputerState::Suspended);
        assert_eq!(
            runtime.calls().last(),
            Some(&RuntimeCall::Stop {
                handle: row.id.to_string(),
                keep_volume: true,
            })
        );
    }

    #[tokio::test]
    async fn illegal_state_transitions_are_rejected() {
        let store = Arc::new(MemoryComputerStore::default());
        let runtime = Arc::new(MemoryRuntime::new());
        let manager = manager(store.clone(), runtime.clone());

        let row = manager
            .create(TENANT, SPACE, USER, input(), t0())
            .await
            .unwrap();
        manager.delete(TENANT, row.id).await.unwrap();

        let err = manager
            .suspend(TENANT, row.id)
            .await
            .expect_err("a destroyed computer cannot be suspended");
        assert!(matches!(
            err,
            ComputerError::IllegalTransition {
                from: ComputerState::Destroyed,
                to: ComputerState::Suspended,
            }
        ));
    }

    #[tokio::test]
    async fn list_hides_destroyed_computers_and_get_reports_missing() {
        let store = Arc::new(MemoryComputerStore::default());
        let runtime = Arc::new(MemoryRuntime::new());
        let manager = manager(store.clone(), runtime.clone());

        let first = manager
            .create(TENANT, SPACE, USER, input(), t0())
            .await
            .unwrap();
        let second = manager
            .create(TENANT, SPACE, USER, input(), t0())
            .await
            .unwrap();
        assert_eq!(manager.list(TENANT, SPACE).await.unwrap().len(), 2);

        manager.delete(TENANT, first.id).await.unwrap();
        let live = manager.list(TENANT, SPACE).await.unwrap();
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].id, second.id);

        // `get` still returns the destroyed row, but an unknown id is NotFound.
        assert_eq!(
            manager.get(TENANT, first.id).await.unwrap().state,
            ComputerState::Destroyed
        );
        let unknown = ComputerId::new(Uuid::from_u128(0xdead));
        assert!(matches!(
            manager.get(TENANT, unknown).await,
            Err(ComputerError::NotFound(_))
        ));
    }

    #[test]
    fn the_quota_defaults_to_two_and_reads_the_environment() {
        assert_eq!(
            max_computers_per_space_from_lookup(|_| None),
            DEFAULT_MAX_COMPUTERS_PER_SPACE
        );
        assert_eq!(
            max_computers_per_space_from_lookup(|key| {
                (key == ENV_MAX_COMPUTERS_PER_SPACE).then(|| " 5 ".to_owned())
            }),
            5
        );
        assert_eq!(
            max_computers_per_space_from_lookup(|key| {
                (key == ENV_MAX_COMPUTERS_PER_SPACE).then(|| "0".to_owned())
            }),
            DEFAULT_MAX_COMPUTERS_PER_SPACE
        );
        assert_eq!(
            max_computers_per_space_from_lookup(|key| {
                (key == ENV_MAX_COMPUTERS_PER_SPACE).then(|| "many".to_owned())
            }),
            DEFAULT_MAX_COMPUTERS_PER_SPACE
        );
    }

    #[test]
    fn computer_state_roundtrips_through_its_db_value() {
        for state in [
            ComputerState::Provisioning,
            ComputerState::Ready,
            ComputerState::Idle,
            ComputerState::Suspended,
            ComputerState::Destroyed,
        ] {
            assert_eq!(ComputerState::from_db(state.as_db()), Some(state));
        }
        assert_eq!(ComputerState::from_db("running"), None);
    }
}
