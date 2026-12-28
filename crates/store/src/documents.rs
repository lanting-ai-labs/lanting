//! Repository for `documents`.
//!
//! A document is the unit of ingestion: `POST /documents` stores the extracted
//! plain text and leaves the row `pending`; the worker claims it
//! ([`claim_next_pending`]), chunks and embeds it, writes `chunks` and flips it
//! to `ready` — or to `failed` with the reason in `error` when any step of the
//! pipeline fails.
//!
//! Every statement filters on `tenant_id` in addition to relying on row level
//! security. The metadata queries never select `content` (it can be large and
//! no API response carries it); only [`claim_next_pending`] reads it.

use lanting_types::{ProjectId, SpaceId};
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::{CollectionId, DocumentId, DocumentRow, DocumentStatus, DocumentWithContent};
use crate::tx::TenantTx;

/// The maximum number of documents a single [`list`] call returns.
pub const MAX_LIST_LIMIT: i64 = 200;

/// The columns [`DocumentRow`] is built from, in declaration order.
///
/// `content` is deliberately absent: see the module docs.
const DOCUMENT_COLUMNS: &str = "id, tenant_id, space_id, collection_id, name, mime, byte_size, \
                                object_key, status, error, created_at, updated_at";
const DOCUMENT_LIST_COLUMNS: &str = "documents.id, documents.tenant_id, documents.space_id, documents.collection_id, \
     documents.name, documents.mime, documents.byte_size, documents.object_key, \
     documents.status, documents.error, documents.created_at, documents.updated_at";

/// Fields required to store an uploaded document.
#[derive(Clone, Debug)]
pub struct NewDocument<'a> {
    /// Space the document lives in.
    pub space_id: SpaceId,
    /// Collection the document is filed into, when it is filed.
    pub collection_id: Option<CollectionId>,
    /// Human readable name.
    pub name: &'a str,
    /// MIME type of the uploaded content.
    pub mime: &'a str,
    /// Extracted plain text; its byte length becomes `byte_size`.
    pub content: &'a str,
    /// Object-storage key when the file was uploaded directly to S3.
    pub object_key: Option<&'a str>,
    /// Declared object size; ignored for inline content.
    pub byte_size: i64,
}

/// Stores a document in `pending` state and returns its metadata row.
///
/// A `collection_id` has to name a collection of the same space, otherwise the
/// call fails with [`StoreError::NotFound`].
pub async fn create(tx: &mut TenantTx<'_>, new: NewDocument<'_>) -> Result<DocumentRow> {
    let id = DocumentId::new(Uuid::new_v4());
    let tenant_id = tx.tenant_id();

    if let Some(collection_id) = new.collection_id {
        ensure_collection_in_space(tx, collection_id, new.space_id).await?;
    }

    let row = sqlx::query_as::<_, DocumentRow>(&format!(
        "INSERT INTO documents
             (id, tenant_id, space_id, collection_id, name, mime, byte_size, content, object_key, status)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'pending')
         RETURNING {DOCUMENT_COLUMNS}"
    ))
    .bind(id.into_inner())
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.collection_id.map(CollectionId::into_inner))
    .bind(new.name)
    .bind(new.mime)
    .bind(if new.object_key.is_some() {
        new.byte_size.max(0)
    } else {
        new.content.len() as i64
    })
    .bind(new.content)
    .bind(new.object_key)
    .fetch_one(tx.conn())
    .await?;

    Ok(row)
}

/// Loads a document by id, or [`StoreError::NotFound`] when it does not exist
/// in this tenant.
pub async fn get(tx: &mut TenantTx<'_>, id: DocumentId) -> Result<DocumentRow> {
    let tenant_id = tx.tenant_id();

    let row = sqlx::query_as::<_, DocumentRow>(&format!(
        "SELECT {DOCUMENT_COLUMNS} FROM documents WHERE tenant_id = $1 AND id = $2"
    ))
    .bind(tenant_id.into_inner())
    .bind(id.into_inner())
    .fetch_optional(tx.conn())
    .await?;

    row.ok_or_else(|| StoreError::not_found("document", id))
}

/// Lists the documents of the tenant, newest first.
///
/// `space_id` and `collection_id` narrow the list; `limit` is clamped to
/// `1..=MAX_LIST_LIMIT`.
pub async fn list(
    tx: &mut TenantTx<'_>,
    space_id: Option<SpaceId>,
    collection_id: Option<CollectionId>,
    project_id: Option<ProjectId>,
    limit: i64,
) -> Result<Vec<DocumentRow>> {
    let tenant_id = tx.tenant_id();
    let limit = limit.clamp(1, MAX_LIST_LIMIT);

    let rows = sqlx::query_as::<_, DocumentRow>(&format!(
        "SELECT {DOCUMENT_LIST_COLUMNS}
           FROM documents
           LEFT JOIN collections AS col
             ON col.id = documents.collection_id
            AND col.tenant_id = documents.tenant_id
          WHERE documents.tenant_id = $1
            AND ($2::uuid IS NULL OR documents.space_id = $2)
            AND ($3::uuid IS NULL OR documents.collection_id = $3)
            AND ($5::uuid IS NULL OR col.project_id = $5)
          ORDER BY documents.created_at DESC, documents.id
          LIMIT $4"
    ))
    .bind(tenant_id.into_inner())
    .bind(space_id.map(SpaceId::into_inner))
    .bind(collection_id.map(CollectionId::into_inner))
    .bind(limit)
    .bind(project_id.map(ProjectId::into_inner))
    .fetch_all(tx.conn())
    .await?;

    Ok(rows)
}

/// Moves a document to `status` and records `error` (clearing it when `None`).
///
/// A document that does not exist in this tenant yields
/// [`StoreError::NotFound`].
pub async fn set_status(
    tx: &mut TenantTx<'_>,
    id: DocumentId,
    status: DocumentStatus,
    error: Option<&str>,
) -> Result<DocumentRow> {
    let tenant_id = tx.tenant_id();

    let row = sqlx::query_as::<_, DocumentRow>(&format!(
        "UPDATE documents
            SET status = $3,
                error = $4,
                updated_at = now()
          WHERE tenant_id = $1 AND id = $2
         RETURNING {DOCUMENT_COLUMNS}"
    ))
    .bind(tenant_id.into_inner())
    .bind(id.into_inner())
    .bind(status.as_db())
    .bind(error)
    .fetch_optional(tx.conn())
    .await?;

    row.ok_or_else(|| StoreError::not_found("document", id))
}

/// Deletes a document; its chunks go with it (`ON DELETE CASCADE`).
///
/// Returns [`StoreError::NotFound`] when the document does not exist in this
/// tenant.
pub async fn delete(tx: &mut TenantTx<'_>, space_id: SpaceId, id: DocumentId) -> Result<()> {
    let tenant_id = tx.tenant_id();

    let deleted = sqlx::query(
        "DELETE FROM documents
          WHERE tenant_id = $1 AND space_id = $2 AND id = $3",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(id.into_inner())
    .execute(tx.conn())
    .await?
    .rows_affected();

    if deleted == 0 {
        return Err(StoreError::not_found("document", id));
    }

    Ok(())
}

/// Atomically claims the oldest `pending` document of the tenant, including
/// its text.
///
/// The row is locked with `FOR UPDATE SKIP LOCKED`, so concurrent workers of
/// the same tenant never ingest the same document, and the document is moved to
/// `indexing` in the same statement — the same claim pattern as
/// [`crate::runs::claim_next`].
pub async fn claim_next_pending(tx: &mut TenantTx<'_>) -> Result<Option<DocumentWithContent>> {
    let tenant_id = tx.tenant_id();

    let row = sqlx::query_as::<_, DocumentWithContent>(
        "WITH next AS (
             SELECT id
               FROM documents
              WHERE tenant_id = $1 AND status = 'pending'
              ORDER BY created_at, id
              LIMIT 1
              FOR UPDATE SKIP LOCKED
         )
         UPDATE documents AS d
            SET status = 'indexing',
                error = NULL,
                updated_at = now()
           FROM next
          WHERE d.tenant_id = $1 AND d.id = next.id
         RETURNING d.*",
    )
    .bind(tenant_id.into_inner())
    .fetch_optional(tx.conn())
    .await?;

    Ok(row)
}

/// Fails with [`StoreError::NotFound`] unless `collection_id` names a
/// collection of `space_id` in this tenant.
async fn ensure_collection_in_space(
    tx: &mut TenantTx<'_>,
    collection_id: CollectionId,
    space_id: SpaceId,
) -> Result<()> {
    let tenant_id = tx.tenant_id();

    let found: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM collections WHERE tenant_id = $1 AND id = $2 AND space_id = $3",
    )
    .bind(tenant_id.into_inner())
    .bind(collection_id.into_inner())
    .bind(space_id.into_inner())
    .fetch_optional(tx.conn())
    .await?;

    match found {
        Some(_) => Ok(()),
        None => Err(StoreError::not_found("collection", collection_id)),
    }
}
