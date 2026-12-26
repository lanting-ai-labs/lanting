//! Knowledge base primitives for the lanting platform (M2).
//!
//! The crate owns everything between a `documents` row and a `GET
//! /knowledge/search` answer, and nothing else:
//!
//! * [`chunk`] — structure aware chunking of document text (pure, heavily
//!   tested);
//! * [`embedding`] — batching and validation around
//!   `lanting_provider::ModelProvider::embed`, plus the
//!   `LANTING_EMBEDDING_DIM` / `LANTING_EMBEDDING_MODEL` configuration;
//! * [`search`] — the hybrid retrieval statement (pgvector cosine + Postgres
//!   full text, fused with Reciprocal Rank Fusion, `k = 60`);
//! * [`ingest`] — the pipeline the worker runs: chunk → embed → store, with
//!   `documents.status` flipped to `failed` (and `error` recorded) on any
//!   failure.
//!
//! # Layering
//!
//! The crate sits on top of `lanting-store` and `lanting-provider`: every
//! database call goes through a `TenantTx` opened by
//! `Store::begin_tenant`, so the row level security policies apply to the
//! knowledge tables exactly as they do to the rest of the schema. The dense and
//! lexical rankings are kept as raw score queries in `lanting-store`
//! (`chunks::search_vector` / `chunks::search_fulltext`); the fusion lives in
//! one SQL statement here, see ADR 0009.
//!
//! # Example
//!
//! ```
//! use lanting_knowledge::{ChunkOptions, chunk_text};
//!
//! let chunks = chunk_text("# Title\n\nsome body text", ChunkOptions::default());
//! assert_eq!(chunks.len(), 1);
//! assert_eq!(chunks[0].char_offset, 0);
//! ```

pub mod chunk;
pub mod embedding;
pub mod error;
pub mod eval;
pub mod extract;
pub mod ingest;
pub mod search;
pub mod storage;

pub use chunk::{Chunk, ChunkOptions, chunk_text};
pub use embedding::{
    DEFAULT_EMBEDDING_DIM, DEFAULT_EMBEDDING_MODEL, EmbedOptions, SCHEMA_EMBEDDING_DIM,
    embed_chunks, embed_chunks_with, embedding_dim, embedding_model, warn_on_dimension_mismatch,
};
pub use error::{KnowledgeError, Result};
pub use eval::{EvalCase, EvalReport, evaluate};
pub use extract::{MAX_EXTRACT_BYTES, extract_text};
pub use ingest::{IngestOptions, IngestOutcome, ingest_document};
pub use search::{DEFAULT_TOP_K, HYBRID_SEARCH_SQL, MAX_TOP_K, RRF_K, SearchHit, hybrid_search};
pub use storage::{DEFAULT_PRESIGN_TTL, S3Store};
