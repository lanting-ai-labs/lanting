//! The document ingestion pipeline: chunk → embed → store.
//!
//! The worker claims a `pending` document ([`lanting_store::documents::claim_next_pending`])
//! and hands it to [`ingest_document`]. The pipeline is deliberately
//! all-or-nothing per document: any failure — a chunking edge case, an
//! embedding outage, a rejected vector dimension — marks the document `failed`
//! with the reason in `documents.error`, so a document is never left in
//! `indexing` and never half searchable.

use lanting_provider::ModelProvider;
use lanting_store::chunks::{self, NewChunk};
use lanting_store::{DocumentStatus, DocumentWithContent, Store, documents};
use lanting_types::TenantId;
use tracing::warn;

use crate::chunk::{ChunkOptions, chunk_text};
use crate::embedding::{
    DEFAULT_BATCH_SIZE, EmbedOptions, embed_chunks_with, embedding_dim, embedding_model,
};
use crate::error::{KnowledgeError, Result};

/// The longest error message stored in `documents.error`, in characters.
///
/// An upstream error body can be arbitrarily long; the column exists to be
/// shown next to the document, not to archive a provider response.
pub const MAX_ERROR_CHARS: usize = 500;

/// How the pipeline chunks and embeds one document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IngestOptions {
    /// Chunking window.
    pub chunk: ChunkOptions,
    /// Embedding model identifier.
    pub embedding_model: String,
    /// Expected embedding dimension.
    pub embedding_dim: usize,
    /// Chunks per `embed` request.
    pub batch_size: usize,
}

impl Default for IngestOptions {
    fn default() -> Self {
        Self {
            chunk: ChunkOptions::default(),
            embedding_model: embedding_model(),
            embedding_dim: embedding_dim(),
            batch_size: DEFAULT_BATCH_SIZE,
        }
    }
}

/// What [`ingest_document`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IngestOutcome {
    /// Number of chunks stored and embedded.
    pub chunks: usize,
}

/// Chunks, embeds and stores one claimed document, then marks it `ready`.
///
/// On failure the document is marked `failed` with the error in
/// `documents.error` (best effort — a failure to record the failure is logged,
/// the original error is still returned) and the error is returned to the
/// caller, which is expected to log it.
pub async fn ingest_document(
    store: &Store,
    tenant_id: TenantId,
    document: &DocumentWithContent,
    provider: &dyn ModelProvider,
    options: &IngestOptions,
) -> Result<IngestOutcome> {
    match index(store, tenant_id, document, provider, options).await {
        Ok(outcome) => Ok(outcome),
        Err(err) => {
            mark_failed(store, tenant_id, document, &err).await;
            Err(err)
        }
    }
}

/// The happy path: chunk, embed, replace the chunks, flip to `ready`.
async fn index(
    store: &Store,
    tenant_id: TenantId,
    document: &DocumentWithContent,
    provider: &dyn ModelProvider,
    options: &IngestOptions,
) -> Result<IngestOutcome> {
    let chunks = chunk_text(&document.content, options.chunk);
    let embed_options = EmbedOptions {
        model: &options.embedding_model,
        batch_size: options.batch_size,
        dimension: options.embedding_dim,
    };
    let vectors = embed_chunks_with(provider, &chunks, &embed_options).await?;

    let mut tx = store.begin_tenant(tenant_id).await?;

    // Re-indexing replaces the chunks of the document; the unique key on
    // (tenant_id, document_id, chunk_index) would otherwise reject the insert.
    chunks::delete_by_document(&mut tx, document.document.id).await?;

    let new_chunks: Vec<NewChunk<'_>> = chunks
        .iter()
        .zip(vectors.iter())
        .enumerate()
        .map(|(index, (chunk, vector))| NewChunk {
            chunk_index: index as i32,
            content: &chunk.content,
            page: chunk.page.map(|page| page as i32),
            char_offset: chunk.char_offset as i32,
            embedding: Some(vector.as_slice()),
        })
        .collect();

    let inserted = chunks::insert_many(&mut tx, document.document.id, &new_chunks).await?;
    documents::set_status(&mut tx, document.document.id, DocumentStatus::Ready, None).await?;
    tx.commit().await?;

    Ok(IngestOutcome { chunks: inserted })
}

/// Records why ingestion failed, so the document does not stay `indexing`.
async fn mark_failed(
    store: &Store,
    tenant_id: TenantId,
    document: &DocumentWithContent,
    error: &KnowledgeError,
) {
    let message = truncate(&error.to_string(), MAX_ERROR_CHARS);

    let result = async {
        let mut tx = store.begin_tenant(tenant_id).await?;
        documents::set_status(
            &mut tx,
            document.document.id,
            DocumentStatus::Failed,
            Some(&message),
        )
        .await?;
        tx.commit().await?;
        Ok::<(), lanting_store::StoreError>(())
    }
    .await;

    if let Err(err) = result {
        warn!(
            document_id = %document.document.id,
            error = %err,
            "could not mark the document as failed"
        );
    }
}

/// `message` cut to at most `max_chars` characters, with an ellipsis when it
/// was cut.
fn truncate(message: &str, max_chars: usize) -> String {
    if message.chars().count() <= max_chars {
        return message.to_owned();
    }
    let mut truncated: String = message.chars().take(max_chars.saturating_sub(1)).collect();
    truncated.push('…');
    truncated
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_error_messages_are_truncated_on_character_boundaries() {
        let message = "错".repeat(MAX_ERROR_CHARS + 10);
        let truncated = truncate(&message, MAX_ERROR_CHARS);
        assert_eq!(truncated.chars().count(), MAX_ERROR_CHARS);
        assert!(truncated.ends_with('…'));
    }

    #[test]
    fn short_error_messages_are_kept_verbatim() {
        assert_eq!(truncate("boom", MAX_ERROR_CHARS), "boom");
        assert_eq!(truncate("", MAX_ERROR_CHARS), "");
    }

    #[test]
    fn the_default_options_match_the_chunk_and_embedding_defaults() {
        let options = IngestOptions::default();
        assert_eq!(options.chunk, ChunkOptions::default());
        assert_eq!(options.batch_size, DEFAULT_BATCH_SIZE);
        assert_eq!(
            options.embedding_dim,
            crate::embedding::DEFAULT_EMBEDDING_DIM
        );
        assert!(!options.embedding_model.is_empty());
    }
}
