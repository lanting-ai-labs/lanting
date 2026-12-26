//! Error type of the knowledge crate.

use lanting_provider::ProviderError;
use lanting_store::StoreError;
use thiserror::Error;

/// Convenience alias used across the crate.
pub type Result<T> = std::result::Result<T, KnowledgeError>;

/// Everything chunking, embedding and retrieval can fail with.
#[derive(Debug, Error)]
pub enum KnowledgeError {
    /// The embedding provider refused or failed the request.
    #[error("embedding failed: {0}")]
    Embed(#[from] ProviderError),

    /// The provider answered with a different number of vectors than it was
    /// asked for.
    #[error("embedding provider returned {actual} vectors for {expected} inputs")]
    EmbedCount {
        /// Number of inputs sent in the batch.
        expected: usize,
        /// Number of vectors the provider returned.
        actual: usize,
    },

    /// A vector did not have the dimension the schema is built for.
    #[error(
        "embedding has dimension {actual}, expected {expected} (see LANTING_EMBEDDING_DIM and chunks.embedding vector(1536))"
    )]
    EmbeddingDimension {
        /// Configured / schema dimension.
        expected: usize,
        /// Dimension the provider returned.
        actual: usize,
    },

    /// A storage statement failed.
    #[error(transparent)]
    Store(#[from] StoreError),
}
