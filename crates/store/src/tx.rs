//! Tenant scoped transaction.

use lanting_types::TenantId;

use crate::error::Result;

/// A database transaction pinned to exactly one tenant.
///
/// Every repository function takes `&mut TenantTx`, so there is no way to run
/// a query against the pool without first opening a tenant context. The
/// context is installed with `set_config('app.tenant_id', $1, true)`, which is
/// transaction local: it disappears with the transaction and can never leak
/// into the next user of the pooled connection.
///
/// Row level security policies in `migrations/0001_init.sql` compare
/// `tenant_id` against that setting, so a query issued here can only ever see
/// rows of this tenant.
pub struct TenantTx<'a> {
    tx: sqlx::Transaction<'a, sqlx::Postgres>,
    tenant_id: TenantId,
}

impl<'a> TenantTx<'a> {
    pub(crate) fn new(tx: sqlx::Transaction<'a, sqlx::Postgres>, tenant_id: TenantId) -> Self {
        Self { tx, tenant_id }
    }

    /// The tenant this transaction is scoped to.
    pub const fn tenant_id(&self) -> TenantId {
        self.tenant_id
    }

    /// The underlying connection, for the repository modules only.
    pub(crate) fn conn(&mut self) -> &mut sqlx::PgConnection {
        self.connection()
    }

    /// The underlying connection, for crates that own tenant scoped SQL of
    /// their own.
    ///
    /// `lanting-knowledge` uses it to run the fused retrieval statement
    /// (`crates/knowledge/src/search.rs`) inside a tenant transaction. The
    /// connection is still the transaction opened by
    /// [`Store::begin_tenant`](crate::Store::begin_tenant), so `app.tenant_id`
    /// is installed and the row level security policies apply exactly as they
    /// do for the repositories.
    pub fn connection(&mut self) -> &mut sqlx::PgConnection {
        &mut self.tx
    }

    /// Commits the transaction.
    ///
    /// Dropping a [`TenantTx`] without calling this rolls the transaction back.
    pub async fn commit(self) -> Result<()> {
        self.tx.commit().await?;
        Ok(())
    }

    /// Rolls the transaction back.
    pub async fn rollback(self) -> Result<()> {
        self.tx.rollback().await?;
        Ok(())
    }
}
