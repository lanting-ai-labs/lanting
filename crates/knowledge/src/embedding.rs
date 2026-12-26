//! Embedding of chunks through `lanting_provider::ModelProvider::embed`.
//!
//! # The dimension is baked into the schema
//!
//! `chunks.embedding` is `vector(1536)` (migration `0003_knowledge.sql`), so the
//! dimension of the vectors the platform stores and queries is a property of
//! the database, not a free running configuration knob. The query embedding is
//! still read from `LANTING_EMBEDDING_DIM` (default [`DEFAULT_EMBEDDING_DIM`],
//! 1536) so a deployment can point the platform at another embedding model
//! without recompiling — but the two must agree:
//!
//! * a different `LANTING_EMBEDDING_DIM` triggers the startup warning of
//!   [`warn_on_dimension_mismatch`] (both the gateway and the worker call it),
//!   and
//! * a vector whose length differs from the configured dimension is rejected
//!   here, before it reaches the database, and fails the document with a
//!   readable error instead of a type error from Postgres.
//!
//! Changing the dimension for real is a migration (`ALTER TABLE chunks ALTER
//! COLUMN embedding TYPE vector(N)` plus a re-index), see ADR 0009.

use lanting_provider::{EmbedRequest, ModelProvider};

use crate::chunk::Chunk;
use crate::error::KnowledgeError;

/// The dimension of `chunks.embedding` in `0003_knowledge.sql`.
pub const SCHEMA_EMBEDDING_DIM: usize = 1536;

/// The dimension used when `LANTING_EMBEDDING_DIM` is unset.
pub const DEFAULT_EMBEDDING_DIM: usize = SCHEMA_EMBEDDING_DIM;

/// Environment variable overriding the embedding dimension.
pub const ENV_EMBEDDING_DIM: &str = "LANTING_EMBEDDING_DIM";

/// Environment variable selecting the embedding model.
pub const ENV_EMBEDDING_MODEL: &str = "LANTING_EMBEDDING_MODEL";

/// The embedding model used when `LANTING_EMBEDDING_MODEL` is unset.
pub const DEFAULT_EMBEDDING_MODEL: &str = "text-embedding-3-small";

/// How many chunks are sent to the provider in one `embed` call.
pub const DEFAULT_BATCH_SIZE: usize = 64;

/// The embedding dimension configured for this process.
///
/// Read from `LANTING_EMBEDDING_DIM`, defaulting to
/// [`DEFAULT_EMBEDDING_DIM`]. An unset, empty or unparsable value falls back
/// to the default instead of failing the process.
pub fn embedding_dim() -> usize {
    embedding_dim_from(|key| std::env::var(key).ok())
}

/// Shared implementation so tests can inject a fake environment.
fn embedding_dim_from(lookup: impl Fn(&str) -> Option<String>) -> usize {
    lookup(ENV_EMBEDDING_DIM)
        .and_then(|value| value.trim().parse::<usize>().ok())
        .filter(|dimension| *dimension > 0)
        .unwrap_or(DEFAULT_EMBEDDING_DIM)
}

/// The embedding model configured for this process.
pub fn embedding_model() -> String {
    embedding_model_from(|key| std::env::var(key).ok())
}

/// Shared implementation so tests can inject a fake environment.
fn embedding_model_from(lookup: impl Fn(&str) -> Option<String>) -> String {
    lookup(ENV_EMBEDDING_MODEL)
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_EMBEDDING_MODEL.to_owned())
}

/// Logs a warning when `LANTING_EMBEDDING_DIM` disagrees with the schema, and
/// returns the configured dimension.
///
/// Call this once at startup (the gateway and the worker both do): a mismatch
/// does not fail the process, but every embedding insert and every dense query
/// will fail until the migration and the environment agree again, so it must
/// be visible in the log of a deployment that never searched anything yet.
pub fn warn_on_dimension_mismatch() -> usize {
    let dimension = embedding_dim();
    if dimension != SCHEMA_EMBEDDING_DIM {
        tracing::warn!(
            configured_dimension = dimension,
            schema_dimension = SCHEMA_EMBEDDING_DIM,
            env = ENV_EMBEDDING_DIM,
            "the configured embedding dimension does not match `chunks.embedding vector(1536)` in 0003_knowledge.sql; embedding writes and dense queries will fail until the migration and the environment agree"
        );
    }
    dimension
}

/// How [`embed_chunks_with`] calls the provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmbedOptions<'a> {
    /// Embedding model identifier passed to the provider.
    pub model: &'a str,
    /// How many chunks go into one `embed` call.
    pub batch_size: usize,
    /// Expected length of every returned vector.
    pub dimension: usize,
}

impl Default for EmbedOptions<'_> {
    fn default() -> Self {
        Self {
            model: DEFAULT_EMBEDDING_MODEL,
            batch_size: DEFAULT_BATCH_SIZE,
            dimension: DEFAULT_EMBEDDING_DIM,
        }
    }
}

/// Embeds `chunks` with the environment configuration.
///
/// One vector per chunk, in chunk order. The call is batched
/// ([`DEFAULT_BATCH_SIZE`] inputs per `embed` request) and validated: a
/// provider that returns the wrong number of vectors, or vectors of the wrong
/// dimension, fails the whole call so the document is marked `failed` instead
/// of storing a half embedded document.
pub async fn embed_chunks(
    provider: &dyn ModelProvider,
    chunks: &[Chunk],
) -> Result<Vec<Vec<f32>>, KnowledgeError> {
    let model = embedding_model();
    let options = EmbedOptions {
        model: &model,
        batch_size: DEFAULT_BATCH_SIZE,
        dimension: embedding_dim(),
    };

    embed_chunks_with(provider, chunks, &options).await
}

/// [`embed_chunks`] with explicit options.
pub async fn embed_chunks_with(
    provider: &dyn ModelProvider,
    chunks: &[Chunk],
    options: &EmbedOptions<'_>,
) -> Result<Vec<Vec<f32>>, KnowledgeError> {
    let batch_size = options.batch_size.max(1);
    let mut vectors = Vec::with_capacity(chunks.len());

    for batch in chunks.chunks(batch_size) {
        let input: Vec<String> = batch.iter().map(|chunk| chunk.content.clone()).collect();
        let returned = provider
            .embed(EmbedRequest {
                model: options.model.to_owned(),
                input,
            })
            .await?;

        if returned.len() != batch.len() {
            return Err(KnowledgeError::EmbedCount {
                expected: batch.len(),
                actual: returned.len(),
            });
        }

        for vector in returned {
            if vector.len() != options.dimension {
                return Err(KnowledgeError::EmbeddingDimension {
                    expected: options.dimension,
                    actual: vector.len(),
                });
            }
            vectors.push(vector);
        }
    }

    Ok(vectors)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use async_trait::async_trait;
    use lanting_provider::{ChatRequest, EventStream, ModelCapabilities, ProviderError};

    use super::*;

    /// A provider that records the requests it receives and returns vectors of
    /// a fixed dimension — or fails, when asked to.
    struct FakeProvider {
        dimension: usize,
        fail: bool,
        /// When set, the next `embed` call answers with this many vectors
        /// instead of one per input.
        count_override: Option<usize>,
        requests: Mutex<Vec<EmbedRequest>>,
    }

    impl FakeProvider {
        fn new(dimension: usize) -> Self {
            Self {
                dimension,
                fail: false,
                count_override: None,
                requests: Mutex::new(Vec::new()),
            }
        }

        fn failing() -> Self {
            Self {
                fail: true,
                ..Self::new(4)
            }
        }

        fn returning(dimension: usize, count: usize) -> Self {
            Self {
                count_override: Some(count),
                ..Self::new(dimension)
            }
        }

        fn requests(&self) -> Vec<EmbedRequest> {
            self.requests.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl ModelProvider for FakeProvider {
        fn name(&self) -> &'static str {
            "fake"
        }

        fn capabilities(&self, _model: &str) -> ModelCapabilities {
            ModelCapabilities::conservative()
        }

        async fn stream_chat(&self, _req: ChatRequest) -> Result<EventStream, ProviderError> {
            Err(ProviderError::Unsupported(
                "fake provider cannot chat".to_owned(),
            ))
        }

        async fn embed(&self, req: EmbedRequest) -> Result<Vec<Vec<f32>>, ProviderError> {
            let count = req.input.len();
            self.requests.lock().unwrap().push(req);

            if self.fail {
                return Err(ProviderError::Http {
                    status: 503,
                    body: "embedding service unavailable".to_owned(),
                });
            }

            let count = self.count_override.unwrap_or(count);
            Ok(vec![vec![0.5; self.dimension]; count])
        }
    }

    fn chunks(count: usize) -> Vec<Chunk> {
        (0..count)
            .map(|index| Chunk {
                content: format!("chunk {index}"),
                char_offset: index * 10,
                page: None,
            })
            .collect()
    }

    fn options(dimension: usize, batch_size: usize) -> EmbedOptions<'static> {
        EmbedOptions {
            model: "fake-embed",
            batch_size,
            dimension,
        }
    }

    #[tokio::test]
    async fn chunks_are_embedded_in_batches_and_keep_their_order() {
        let provider = FakeProvider::new(4);
        let vectors = embed_chunks_with(&provider, &chunks(5), &options(4, 2))
            .await
            .unwrap();

        assert_eq!(vectors.len(), 5);
        assert!(vectors.iter().all(|vector| vector.len() == 4));

        let requests = provider.requests();
        assert_eq!(requests.len(), 3, "5 chunks in batches of 2 is 3 calls");
        assert_eq!(requests[0].input, vec!["chunk 0", "chunk 1"]);
        assert_eq!(requests[1].input, vec!["chunk 2", "chunk 3"]);
        assert_eq!(requests[2].input, vec!["chunk 4"]);
        assert!(requests.iter().all(|request| request.model == "fake-embed"));
    }

    #[tokio::test]
    async fn an_empty_chunk_list_makes_no_call() {
        let provider = FakeProvider::new(4);
        let vectors = embed_chunks_with(&provider, &[], &options(4, 2))
            .await
            .unwrap();
        assert!(vectors.is_empty());
        assert!(provider.requests().is_empty());
    }

    #[tokio::test]
    async fn a_provider_failure_is_reported() {
        let provider = FakeProvider::failing();
        let err = embed_chunks_with(&provider, &chunks(2), &options(4, 2))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("embedding failed"));
        assert!(err.to_string().contains("503"));
    }

    #[tokio::test]
    async fn a_vector_of_the_wrong_dimension_is_rejected() {
        let provider = FakeProvider::new(3);
        let err = embed_chunks_with(&provider, &chunks(1), &options(4, 2))
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            KnowledgeError::EmbeddingDimension {
                expected: 4,
                actual: 3
            }
        ));
    }

    #[tokio::test]
    async fn a_wrong_number_of_vectors_is_rejected() {
        let provider = FakeProvider::returning(4, 3);
        let err = embed_chunks_with(&provider, &chunks(2), &options(4, 2))
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            KnowledgeError::EmbedCount {
                expected: 2,
                actual: 3
            }
        ));
    }

    #[test]
    fn the_dimension_is_read_from_the_environment_with_a_safe_default() {
        assert_eq!(embedding_dim_from(|_| None), DEFAULT_EMBEDDING_DIM);
        assert_eq!(
            embedding_dim_from(|_| Some(String::new())),
            DEFAULT_EMBEDDING_DIM
        );
        assert_eq!(
            embedding_dim_from(|_| Some("not-a-number".to_owned())),
            DEFAULT_EMBEDDING_DIM
        );
        assert_eq!(
            embedding_dim_from(|_| Some("0".to_owned())),
            DEFAULT_EMBEDDING_DIM
        );
        assert_eq!(
            embedding_dim_from(|key| (key == ENV_EMBEDDING_DIM).then(|| " 2048 ".to_owned())),
            2048
        );
        assert_eq!(DEFAULT_EMBEDDING_DIM, SCHEMA_EMBEDDING_DIM);
    }

    #[test]
    fn the_embedding_model_is_read_from_the_environment_with_a_default() {
        assert_eq!(embedding_model_from(|_| None), DEFAULT_EMBEDDING_MODEL);
        assert_eq!(
            embedding_model_from(|_| Some("  ".to_owned())),
            DEFAULT_EMBEDDING_MODEL
        );
        assert_eq!(
            embedding_model_from(
                |key| (key == ENV_EMBEDDING_MODEL).then(|| "embed-small".to_owned())
            ),
            "embed-small"
        );
    }
}
