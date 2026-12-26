//! Storage seam of the run executor.
//!
//! [`RunStorage`] is the small set of operations the executor needs. The
//! production implementation, [`PgRunStorage`], goes through
//! [`store::Store::begin_tenant`] for every call, so every statement runs
//! inside a transaction pinned to the tenant of the run. The trait exists so
//! the executor's event sequence can be tested with an in-memory double
//! instead of a database.

use async_trait::async_trait;
use serde_json::Value;
use store::{MessageRow, Store, StoreError, messages, runs};
use types::{EventSeq, MessageId, Part, Role, RunEventKind, RunId, RunStatus, SessionId, TenantId};

/// The run row fields the executor needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunRecord {
    /// Session the run belongs to.
    pub session_id: SessionId,
    /// Model the run executes against.
    pub model: String,
    /// Current lifecycle state.
    pub status: RunStatus,
}

/// The message fields the executor needs when rebuilding a conversation.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredMessage {
    /// Author role.
    pub role: Role,
    /// Ordered content parts.
    pub parts: Vec<Part>,
    /// Run that produced the message, when known.
    pub run_id: Option<RunId>,
}

impl From<MessageRow> for StoredMessage {
    fn from(row: MessageRow) -> Self {
        Self {
            role: row.role,
            parts: row.parts,
            run_id: row.run_id,
        }
    }
}

/// The assistant message the executor writes when a run completes.
#[derive(Clone, Debug, PartialEq)]
pub struct NewAssistantMessage {
    /// Session the message belongs to.
    pub session_id: SessionId,
    /// Run that produced the message.
    pub run_id: RunId,
    /// Folded content parts.
    pub parts: Vec<Part>,
}

/// Everything the executor reads or writes.
#[async_trait]
pub trait RunStorage: Send + Sync {
    /// Loads the run being executed.
    async fn load_run(&self, tenant_id: TenantId, run_id: RunId) -> Result<RunRecord, StoreError>;

    /// Loads the messages of `session_id`, oldest first.
    async fn load_messages(
        &self,
        tenant_id: TenantId,
        session_id: SessionId,
    ) -> Result<Vec<StoredMessage>, StoreError>;

    /// Moves the run to `status`, recording `error` when given.
    async fn set_status(
        &self,
        tenant_id: TenantId,
        run_id: RunId,
        status: RunStatus,
        error: Option<Value>,
    ) -> Result<(), StoreError>;

    /// Appends `kinds` to the run's event log and returns their sequence
    /// numbers, in order.
    async fn append_events(
        &self,
        tenant_id: TenantId,
        run_id: RunId,
        kinds: &[RunEventKind],
    ) -> Result<Vec<EventSeq>, StoreError>;

    /// Stores the assistant message of a completed run.
    async fn insert_message(
        &self,
        tenant_id: TenantId,
        message: NewAssistantMessage,
    ) -> Result<MessageId, StoreError>;
}

/// [`RunStorage`] backed by PostgreSQL.
#[derive(Clone)]
pub struct PgRunStorage {
    store: Store,
}

impl PgRunStorage {
    /// Wraps a [`Store`]; cloning the handle is cheap.
    pub fn new(store: Store) -> Self {
        Self { store }
    }
}

#[async_trait]
impl RunStorage for PgRunStorage {
    async fn load_run(&self, tenant_id: TenantId, run_id: RunId) -> Result<RunRecord, StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let row = runs::get(&mut tx, run_id).await?;
        tx.commit().await?;

        Ok(RunRecord {
            session_id: row.session_id,
            model: row.model,
            status: row.status,
        })
    }

    async fn load_messages(
        &self,
        tenant_id: TenantId,
        session_id: SessionId,
    ) -> Result<Vec<StoredMessage>, StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let rows = messages::list_by_session(&mut tx, session_id, messages::MAX_LIST_LIMIT).await?;
        tx.commit().await?;

        Ok(rows.into_iter().map(StoredMessage::from).collect())
    }

    async fn set_status(
        &self,
        tenant_id: TenantId,
        run_id: RunId,
        status: RunStatus,
        error: Option<Value>,
    ) -> Result<(), StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        runs::set_status(&mut tx, run_id, status, error).await?;
        tx.commit().await?;

        Ok(())
    }

    async fn append_events(
        &self,
        tenant_id: TenantId,
        run_id: RunId,
        kinds: &[RunEventKind],
    ) -> Result<Vec<EventSeq>, StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let mut seqs = Vec::with_capacity(kinds.len());
        for kind in kinds {
            seqs.push(runs::append_event(&mut tx, run_id, kind).await?);
        }
        tx.commit().await?;

        Ok(seqs)
    }

    async fn insert_message(
        &self,
        tenant_id: TenantId,
        message: NewAssistantMessage,
    ) -> Result<MessageId, StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let row = messages::insert(
            &mut tx,
            messages::NewMessage {
                session_id: message.session_id,
                role: Role::Assistant,
                parts: &message.parts,
                run_id: Some(message.run_id),
            },
        )
        .await?;
        tx.commit().await?;

        Ok(row.id)
    }
}
