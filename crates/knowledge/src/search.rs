//! Hybrid retrieval: pgvector cosine similarity and Postgres full text search,
//! fused with Reciprocal Rank Fusion (RRF).
//!
//! Both rankings are produced inside **one** SQL statement so the database
//! resolves the tenant, space and collection filters once and the fused score
//! never has to be recomputed in Rust:
//!
//! * `semantic` ranks the chunks of the space by `embedding <=> $3::vector`
//!   (cosine distance, the operator the HNSW index `chunks_embedding_hnsw_idx`
//!   is built for),
//! * `fulltext` ranks them by `ts_rank_cd(tsv, websearch_to_tsquery(...))`
//!   (the GIN index `chunks_tsv_gin_idx` serves the `@@` predicate),
//! * `rrf` adds `1 / (60 + rank)` per candidate and sums the contributions, so
//!   a chunk that ranks high in *both* lists wins over one that is only first
//!   in one of them.
//!
//! `k = 60` is the constant from the original RRF paper (Cormack et al. 2009);
//! it flattens the influence of the top ranks enough that a single ranking
//! cannot dominate. The raw score of each ranking is what
//! `lanting_store::chunks::{search_vector, search_fulltext}` return — the
//! fusion below is the only place the two are combined.
//!
//! # Degraded mode
//!
//! The query embedding is nullable: when the embedding service is unavailable
//! (or no embedding provider is configured) `$3` is `NULL`, the `semantic` CTE
//! yields no rows and the fused ranking degrades to the lexical one. Search
//! keeps working instead of returning an error.

use lanting_store::chunks::vector_literal;
use lanting_store::{ChunkId, CollectionId, DocumentId, StoreError, TenantTx};
use lanting_types::{ProjectId, SpaceId};
use serde::{Deserialize, Serialize};

/// The RRF constant `k`: the fused score of a candidate is
/// `SUM(1 / (RRF_K + rank))` over the rankings it appears in.
pub const RRF_K: i32 = 60;

/// Default `top_k` of a search request.
pub const DEFAULT_TOP_K: i64 = 10;

/// Upper bound of `top_k`; larger requests are clamped.
pub const MAX_TOP_K: i64 = 50;

/// The fused retrieval statement.
///
/// `$1` tenant, `$2` space, `$3` query embedding (text literal cast to
/// `vector`, `NULL` to search lexically only), `$4` collection filter
/// (`NULL` searches every collection), `$5` candidate/top-k limit, `$6` query
/// text, `$7` project filter (`NULL` searches every project and space-level
/// files).
pub const HYBRID_SEARCH_SQL: &str = "WITH semantic AS (
    SELECT c.id AS chunk_id,
           ROW_NUMBER() OVER (ORDER BY c.embedding <=> $3::vector) AS rank
      FROM chunks AS c
      JOIN documents AS d
        ON d.id = c.document_id
       AND d.tenant_id = c.tenant_id
      LEFT JOIN collections AS col
        ON col.id = d.collection_id
       AND col.tenant_id = d.tenant_id
     WHERE c.tenant_id = $1
       AND c.space_id = $2
       AND $3::vector IS NOT NULL
       AND c.embedding IS NOT NULL
       AND ($4::uuid IS NULL OR d.collection_id = $4)
       AND ($7::uuid IS NULL OR col.project_id = $7)
     ORDER BY c.embedding <=> $3::vector
     LIMIT $5
),
fulltext AS (
    SELECT c.id AS chunk_id,
           ROW_NUMBER() OVER (
               ORDER BY ts_rank_cd(c.tsv, websearch_to_tsquery('english', $6)) DESC
           ) AS rank
      FROM chunks AS c
      JOIN documents AS d
        ON d.id = c.document_id
       AND d.tenant_id = c.tenant_id
      LEFT JOIN collections AS col
        ON col.id = d.collection_id
       AND col.tenant_id = d.tenant_id
     WHERE c.tenant_id = $1
       AND c.space_id = $2
       AND ($4::uuid IS NULL OR d.collection_id = $4)
       AND ($7::uuid IS NULL OR col.project_id = $7)
       AND c.tsv @@ websearch_to_tsquery('english', $6)
     ORDER BY ts_rank_cd(c.tsv, websearch_to_tsquery('english', $6)) DESC
     LIMIT $5
),
rrf AS (
    SELECT chunk_id,
           SUM(1.0::float8 / (60 + rank)) AS score
      FROM (
            SELECT chunk_id, rank FROM semantic
            UNION ALL
            SELECT chunk_id, rank FROM fulltext
           ) AS ranked
     GROUP BY chunk_id
)
SELECT c.id AS chunk_id,
       c.document_id,
       d.name AS document_name,
       c.content,
       c.page,
       c.char_offset,
       rrf.score
  FROM rrf
  JOIN chunks AS c ON c.id = rrf.chunk_id AND c.tenant_id = $1
  JOIN documents AS d ON d.id = c.document_id AND d.tenant_id = $1
 ORDER BY rrf.score DESC, c.id
 LIMIT $5";

/// One hit of a hybrid search.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SearchHit {
    /// Identifier of the matching chunk.
    pub chunk_id: ChunkId,
    /// Document the chunk belongs to.
    pub document_id: DocumentId,
    /// Name of that document.
    pub document_name: String,
    /// Chunk text.
    pub content: String,
    /// Page number, when the extractor reported one.
    pub page: Option<i32>,
    /// Offset of the chunk in the source text, in characters.
    pub char_offset: i32,
    /// Fused RRF score; higher is better.
    pub score: f64,
}

impl<'r> sqlx::FromRow<'r, sqlx::postgres::PgRow> for SearchHit {
    fn from_row(row: &'r sqlx::postgres::PgRow) -> Result<Self, sqlx::Error> {
        use sqlx::Row as _;

        Ok(Self {
            chunk_id: ChunkId::new(row.try_get("chunk_id")?),
            document_id: DocumentId::new(row.try_get("document_id")?),
            document_name: row.try_get("document_name")?,
            content: row.try_get("content")?,
            page: row.try_get("page")?,
            char_offset: row.try_get("char_offset")?,
            score: row.try_get("score")?,
        })
    }
}

/// Runs the hybrid search of `space_id` inside the tenant transaction `tx`.
///
/// `embedding` is the embedded query; `None` searches lexically only. The
/// statement runs on `tx`'s connection, so `app.tenant_id` is installed and the
/// row level security policies of `chunks` and `documents` apply.
pub async fn hybrid_search(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    query: &str,
    embedding: Option<&[f32]>,
    collection_id: Option<CollectionId>,
    project_id: Option<ProjectId>,
    limit: i64,
) -> Result<Vec<SearchHit>, StoreError> {
    let tenant_id = tx.tenant_id();
    let limit = limit.clamp(1, MAX_TOP_K);
    let vector = embedding.map(vector_literal);

    let hits = sqlx::query_as::<_, SearchHit>(HYBRID_SEARCH_SQL)
        .bind(tenant_id.into_inner())
        .bind(space_id.into_inner())
        .bind(vector)
        .bind(collection_id.map(CollectionId::into_inner))
        .bind(limit)
        .bind(query)
        .bind(project_id.map(ProjectId::into_inner))
        .fetch_all(tx.connection())
        .await?;

    Ok(hits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fusion_is_reciprocal_rank_fusion_with_k_60() {
        assert_eq!(RRF_K, 60);
        assert!(
            HYBRID_SEARCH_SQL.contains(&format!("1.0::float8 / ({RRF_K} + rank)")),
            "the fused score must be 1 / (k + rank)"
        );
        assert!(
            HYBRID_SEARCH_SQL.contains("rrf AS ("),
            "the fused CTE must be named rrf"
        );
        assert!(HYBRID_SEARCH_SQL.contains("UNION ALL"));
        assert!(HYBRID_SEARCH_SQL.contains("GROUP BY chunk_id"));
        assert!(HYBRID_SEARCH_SQL.contains("ORDER BY rrf.score DESC"));
    }

    #[test]
    fn both_rankings_are_part_of_the_statement() {
        // Dense side: cosine distance operator, the one the HNSW index serves.
        assert!(HYBRID_SEARCH_SQL.contains("c.embedding <=> $3::vector"));
        // Lexical side: tsvector match with a web style query parser.
        assert!(HYBRID_SEARCH_SQL.contains("c.tsv @@ websearch_to_tsquery('english', $6)"));
        assert!(HYBRID_SEARCH_SQL.contains("ts_rank_cd(c.tsv"));
        // Both CTEs feed the fusion.
        assert!(HYBRID_SEARCH_SQL.contains("SELECT chunk_id, rank FROM semantic"));
        assert!(HYBRID_SEARCH_SQL.contains("SELECT chunk_id, rank FROM fulltext"));
    }

    #[test]
    fn every_ranking_filters_on_tenant_space_and_collection() {
        for cte in ["semantic", "fulltext"] {
            let start = HYBRID_SEARCH_SQL
                .find(&format!("{cte} AS ("))
                .unwrap_or_else(|| panic!("{cte} CTE must exist"));
            let rest = &HYBRID_SEARCH_SQL[start..];
            let body = &rest[..rest.find("),\n").unwrap_or(rest.len())];
            assert!(
                body.contains("c.tenant_id = $1"),
                "{cte} must filter on tenant_id: {body}"
            );
            assert!(
                body.contains("c.space_id = $2"),
                "{cte} must filter on space_id: {body}"
            );
            assert!(
                body.contains("($4::uuid IS NULL OR d.collection_id = $4)"),
                "{cte} must honour the collection filter: {body}"
            );
            assert!(
                body.contains("($7::uuid IS NULL OR col.project_id = $7)"),
                "{cte} must honour the project filter: {body}"
            );
        }
    }

    #[test]
    fn the_query_embedding_is_optional_so_search_degrades_to_full_text() {
        assert!(HYBRID_SEARCH_SQL.contains("AND $3::vector IS NOT NULL"));
        assert!(HYBRID_SEARCH_SQL.contains("AND c.embedding IS NOT NULL"));
    }

    #[test]
    fn the_final_projection_carries_the_contract_fields() {
        for column in [
            "c.id AS chunk_id",
            "c.document_id",
            "d.name AS document_name",
            "c.content",
            "c.page",
            "c.char_offset",
            "rrf.score",
        ] {
            assert!(
                HYBRID_SEARCH_SQL.contains(column),
                "the result must project `{column}`"
            );
        }
    }

    #[test]
    fn top_k_is_clamped_to_the_supported_range() {
        assert_eq!(DEFAULT_TOP_K, 10);
        assert_eq!(MAX_TOP_K, 50);
        // `MAX_TOP_K >= DEFAULT_TOP_K` is checked at compile time so a later
        // edit cannot make the default unreachable.
        const { assert!(MAX_TOP_K >= DEFAULT_TOP_K) };
    }
}
