//! The storage seam behind [`ComputerManager`](crate::ComputerManager).
//!
//! [`ComputerStore`] is deliberately narrow: the five operations the manager
//! needs. [`PgComputerStore`] implements it on top of
//! `lanting_store::computers`, opening a `Store::begin_tenant` transaction for
//! every call, so every statement runs inside the caller's tenant and the row
//! level security policy of `computers` applies.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use lanting_store::{ComputerId, ComputerRow, ComputerState, Store, StoreError, computers};
use lanting_types::{SpaceId, TenantId, UserId};

use crate::error::ComputerError;

/// Fields required to insert a new computer row.
///
/// The state is always `provisioning` at insert time; the manager flips it to
/// `ready` once the runtime answered.
#[derive(Clone, Debug)]
pub struct NewComputer {
    /// Space the computer lives in.
    pub space_id: SpaceId,
    /// User that owns the computer.
    pub owner_user_id: UserId,
    /// Human readable name.
    pub name: String,
    /// Container image to run.
    pub image: String,
    /// CPU limit in whole cores.
    pub cpu_limit: i32,
    /// Memory limit in MiB.
    pub memory_mb: i32,
    /// Key of the persistent workspace volume.
    pub volume_key: String,
    /// Lease deadline, when the computer expires on its own.
    pub expires_at: Option<DateTime<Utc>>,
}

/// The persistence operations [`ComputerManager`](crate::ComputerManager)
/// needs.
#[async_trait]
pub trait ComputerStore: Send + Sync {
    /// Inserts a computer in `provisioning` state and returns the stored row.
    async fn insert(
        &self,
        tenant_id: TenantId,
        new: NewComputer,
    ) -> Result<ComputerRow, ComputerError>;

    /// Loads a computer, returning `None` when it does not exist in this
    /// tenant.
    async fn get(
        &self,
        tenant_id: TenantId,
        id: ComputerId,
    ) -> Result<Option<ComputerRow>, ComputerError>;

    /// Lists every live (not `destroyed`) computer of one space, newest first.
    async fn list(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<ComputerRow>, ComputerError>;

    /// Counts the live (not `destroyed`) computers of one space.
    async fn count_active(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<i64, ComputerError>;

    /// Moves a computer to `state` and returns the updated row.
    async fn update_state(
        &self,
        tenant_id: TenantId,
        id: ComputerId,
        state: ComputerState,
    ) -> Result<ComputerRow, ComputerError>;
}

/// [`ComputerStore`] backed by PostgreSQL.
#[derive(Clone)]
pub struct PgComputerStore {
    store: Store,
}

impl PgComputerStore {
    /// Wraps a [`Store`]; every call opens a tenant transaction.
    pub fn new(store: Store) -> Self {
        Self { store }
    }
}

fn map_store_error(id: ComputerId, err: StoreError) -> ComputerError {
    if err.is_not_found() {
        ComputerError::NotFound(id)
    } else {
        ComputerError::Store(err)
    }
}

#[async_trait]
impl ComputerStore for PgComputerStore {
    async fn insert(
        &self,
        tenant_id: TenantId,
        new: NewComputer,
    ) -> Result<ComputerRow, ComputerError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let row = computers::create(
            &mut tx,
            computers::NewComputer {
                space_id: new.space_id,
                owner_user_id: new.owner_user_id,
                name: &new.name,
                image: &new.image,
                cpu_limit: new.cpu_limit,
                memory_mb: new.memory_mb,
                volume_key: &new.volume_key,
                expires_at: new.expires_at,
            },
        )
        .await?;
        tx.commit().await?;

        Ok(row)
    }

    async fn get(
        &self,
        tenant_id: TenantId,
        id: ComputerId,
    ) -> Result<Option<ComputerRow>, ComputerError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let row = match computers::get(&mut tx, id).await {
            Ok(row) => Some(row),
            Err(err) if err.is_not_found() => None,
            Err(err) => return Err(err.into()),
        };
        tx.commit().await?;

        Ok(row)
    }

    async fn list(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<ComputerRow>, ComputerError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let rows = computers::list(&mut tx, Some(space_id), computers::MAX_LIST_LIMIT).await?;
        tx.commit().await?;

        Ok(rows)
    }

    async fn count_active(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<i64, ComputerError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let count = computers::count_active(&mut tx, space_id).await?;
        tx.commit().await?;

        Ok(count)
    }

    async fn update_state(
        &self,
        tenant_id: TenantId,
        id: ComputerId,
        state: ComputerState,
    ) -> Result<ComputerRow, ComputerError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let row = computers::update_state(&mut tx, id, state)
            .await
            .map_err(|err| map_store_error(id, err))?;
        tx.commit().await?;

        Ok(row)
    }
}
