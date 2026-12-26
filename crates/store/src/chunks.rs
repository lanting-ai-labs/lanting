//! Repository for `chunks`.
//!
//! A chunk is one embedded slice of a document. The two search functions here
//! return the **raw** score of one ranking each (cosine similarity for the
//! dense side, `ts_rank_cd` for the lexical side); the Reciprocal Rank Fusion
//! that combines them lives in one SQL statement in
//! `crates/knowledge/src/search.rs`, so the fused ranking can be inspected and
//! asserted statically in one place.
//!
//! # Vectors without a driver extension
//!
//! The `vector(1536)` column is written and queried as a text literal cast to
//! `vector` (`$n::vector`), built by [`vector_literal`]. pgvector allows an
//! explicit cast from a string type to `vector` through the type's input
//! function, so no extra crate is needed to talk to the column.

use lanting_types::SpaceId;
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::{ChunkId, CitationRow, CollectionId, DocumentId, ScoredChunkRow};
use crate::tx::TenantTx;

/// The maximum number of candidates a single search call returns.
pub const MAX_SEARCH_LIMIT: i64 = 200;

/// Loads one chunk with the document metadata needed for citation jumps.
pub async fn citation(tx: &mut TenantTx<'_>, chunk_id: ChunkId) -> Result<CitationRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, CitationRow>(
        "SELECT c.id AS chunk_id, c.document_id, d.name AS document_name,
                c.content, c.page, c.char_offset
           FROM chunks AS c
           JOIN documents AS d ON d.id = c.document_id AND d.tenant_id = c.tenant_id
          WHERE c.tenant_id = $1 AND c.id = $2",
    )
    .bind(tenant_id.into_inner())
    .bind(chunk_id.into_inner())
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("chunk", chunk_id))
}

/// Inserts one chunk, copying `space_id` from the document row.
///
/// The `SELECT … FROM documents` makes the statement a no-op (zero rows) when
/// the document does not exist in this tenant, which [`insert_many`] turns into
/// [`StoreError::NotFound`]. `tsv` is a generated column and is not written.
const INSERT_CHUNK_SQL: &str = "INSERT INTO chunks
     (id, tenant_id, space_id, document_id, chunk_index, content, page, char_offset, embedding)
 SELECT $1, $2, d.space_id, d.id, $3, $4, $5, $6, $7::vector
   FROM documents AS d
  WHERE d.tenant_id = $2 AND d.id = $8";

/// Dense retrieval: the nearest chunks by cosine distance, with the raw
/// similarity (`1 - distance`) as `score`.
///
/// `$3` filters on the collection (`NULL` searches every collection) and
/// `$5` bounds the candidate list.
const SEARCH_VECTOR_SQL: &str = "SELECT c.id AS chunk_id,
        c.document_id,
        d.name AS document_name,
        c.content,
        c.page,
        c.char_offset,
        (1.0 - (c.embedding <=> $4::vector)) AS score
   FROM chunks AS c
   JOIN documents AS d ON d.id = c.document_id AND d.tenant_id = c.tenant_id
  WHERE c.tenant_id = $1
    AND c.space_id = $2
    AND ($3::uuid IS NULL OR d.collection_id = $3)
    AND c.embedding IS NOT NULL
  ORDER BY c.embedding <=> $4::vector
  LIMIT $5";

/// Lexical retrieval: the chunks whose `tsv` matches `websearch_to_tsquery`,
/// with `ts_rank_cd` as the raw `score`.
const SEARCH_FULLTEXT_SQL: &str = "SELECT c.id AS chunk_id,
        c.document_id,
        d.name AS document_name,
        c.content,
        c.page,
        c.char_offset,
        ts_rank_cd(c.tsv, websearch_to_tsquery('english', $3)) AS score
   FROM chunks AS c
   JOIN documents AS d ON d.id = c.document_id AND d.tenant_id = c.tenant_id
  WHERE c.tenant_id = $1
    AND c.space_id = $2
    AND ($4::uuid IS NULL OR d.collection_id = $4)
    AND c.tsv @@ websearch_to_tsquery('english', $3)
  ORDER BY score DESC, c.id
  LIMIT $5";

/// One chunk to insert.
#[derive(Clone, Debug)]
pub struct NewChunk<'a> {
    /// Zero based position inside the document, unique per document.
    pub chunk_index: i32,
    /// Chunk text.
    pub content: &'a str,
    /// Page number, when the extractor reported one.
    pub page: Option<i32>,
    /// Offset of the chunk in the source text, in characters.
    pub char_offset: i32,
    /// Embedding of `content`; `None` stores a chunk that is only reachable
    /// through full text search.
    pub embedding: Option<&'a [f32]>,
}

/// Formats `values` as the text literal pgvector accepts (`[0.5,-1]`).
///
/// `f32`'s `Display` prints the shortest decimal string that round-trips, so
/// the literal carries the same numbers the provider returned.
pub fn vector_literal(values: &[f32]) -> String {
    let mut out = String::with_capacity(values.len() * 10 + 2);
    out.push('[');
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str(&value.to_string());
    }
    out.push(']');
    out
}

/// Inserts every chunk of one document and returns how many were stored.
///
/// The caller is expected to have deleted the previous chunks of the document
/// ([`delete_by_document`]) in the same transaction; the unique key
/// `chunks (tenant_id, document_id, chunk_index)` turns a double insert into
/// [`StoreError::Conflict`] instead of a duplicate.
pub async fn insert_many(
    tx: &mut TenantTx<'_>,
    document_id: DocumentId,
    chunks: &[NewChunk<'_>],
) -> Result<usize> {
    let tenant_id = tx.tenant_id();
    let mut inserted = 0;

    for chunk in chunks {
        let embedding = chunk.embedding.map(vector_literal);
        let result = sqlx::query(INSERT_CHUNK_SQL)
            .bind(ChunkId::new(Uuid::new_v4()).into_inner())
            .bind(tenant_id.into_inner())
            .bind(chunk.chunk_index)
            .bind(chunk.content)
            .bind(chunk.page)
            .bind(chunk.char_offset)
            .bind(embedding)
            .bind(document_id.into_inner())
            .execute(tx.conn())
            .await?;

        if result.rows_affected() == 0 {
            return Err(StoreError::not_found("document", document_id));
        }
        inserted += 1;
    }

    Ok(inserted)
}

/// Deletes every chunk of a document and returns how many were removed.
///
/// Deleting a document already removes its chunks through `ON DELETE CASCADE`;
/// this is the explicit form the worker uses before re-indexing a document.
pub async fn delete_by_document(tx: &mut TenantTx<'_>, document_id: DocumentId) -> Result<u64> {
    let tenant_id = tx.tenant_id();

    let deleted = sqlx::query("DELETE FROM chunks WHERE tenant_id = $1 AND document_id = $2")
        .bind(tenant_id.into_inner())
        .bind(document_id.into_inner())
        .execute(tx.conn())
        .await?
        .rows_affected();

    Ok(deleted)
}

/// Dense search: the chunks of `space_id` closest to `embedding`.
///
/// Returns the raw cosine similarity as `score`; the ranking is *not* fused
/// here (see the module docs). `limit` is clamped to `1..=MAX_SEARCH_LIMIT`.
pub async fn search_vector(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    embedding: &[f32],
    collection_id: Option<CollectionId>,
    limit: i64,
) -> Result<Vec<ScoredChunkRow>> {
    let tenant_id = tx.tenant_id();
    let limit = limit.clamp(1, MAX_SEARCH_LIMIT);
    let vector = vector_literal(embedding);

    let rows = sqlx::query_as::<_, ScoredChunkRow>(SEARCH_VECTOR_SQL)
        .bind(tenant_id.into_inner())
        .bind(space_id.into_inner())
        .bind(collection_id.map(CollectionId::into_inner))
        .bind(vector)
        .bind(limit)
        .fetch_all(tx.conn())
        .await?;

    Ok(rows)
}

/// Lexical search: the chunks of `space_id` matching `query`.
///
/// Returns the raw `ts_rank_cd` as `score`; the ranking is *not* fused here
/// (see the module docs). `limit` is clamped to `1..=MAX_SEARCH_LIMIT`.
pub async fn search_fulltext(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    query: &str,
    collection_id: Option<CollectionId>,
    limit: i64,
) -> Result<Vec<ScoredChunkRow>> {
    let tenant_id = tx.tenant_id();
    let limit = limit.clamp(1, MAX_SEARCH_LIMIT);

    let rows = sqlx::query_as::<_, ScoredChunkRow>(SEARCH_FULLTEXT_SQL)
        .bind(tenant_id.into_inner())
        .bind(space_id.into_inner())
        .bind(query)
        .bind(collection_id.map(CollectionId::into_inner))
        .bind(limit)
        .fetch_all(tx.conn())
        .await?;

    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vector_literal_formats_pgvector_input() {
        assert_eq!(vector_literal(&[]), "[]");
        assert_eq!(vector_literal(&[0.5]), "[0.5]");
        assert_eq!(vector_literal(&[0.5, -1.0, 0.25]), "[0.5,-1,0.25]");
    }

    #[test]
    fn the_search_statements_filter_on_the_tenant_first() {
        for sql in [SEARCH_VECTOR_SQL, SEARCH_FULLTEXT_SQL] {
            assert!(
                sql.contains("WHERE c.tenant_id = $1"),
                "every search must filter on tenant_id, got: {sql}"
            );
            assert!(
                sql.contains("AND c.space_id = $2"),
                "every search must filter on space_id, got: {sql}"
            );
        }
    }

    #[test]
    fn the_dense_search_uses_the_cosine_operator() {
        assert!(SEARCH_VECTOR_SQL.contains("<=> $4::vector"));
        assert!(SEARCH_VECTOR_SQL.contains("ORDER BY c.embedding <=> $4::vector"));
        assert!(SEARCH_VECTOR_SQL.contains("c.embedding IS NOT NULL"));
    }

    #[test]
    fn the_lexical_search_uses_the_tsvector_operator() {
        assert!(SEARCH_FULLTEXT_SQL.contains("websearch_to_tsquery('english', $3)"));
        assert!(SEARCH_FULLTEXT_SQL.contains("c.tsv @@ websearch_to_tsquery"));
        assert!(SEARCH_FULLTEXT_SQL.contains("ts_rank_cd(c.tsv"));
    }

    #[test]
    fn the_insert_copies_space_id_from_the_document() {
        assert!(INSERT_CHUNK_SQL.contains("SELECT $1, $2, d.space_id, d.id"));
        assert!(INSERT_CHUNK_SQL.contains("WHERE d.tenant_id = $2 AND d.id = $8"));
        // `tsv` is a generated column: writing it would be rejected.
        assert!(!INSERT_CHUNK_SQL.contains("tsv"));
    }
}
