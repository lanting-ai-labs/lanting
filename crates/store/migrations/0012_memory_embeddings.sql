-- lanting M5: dense recall for long-term memories.

ALTER TABLE memories ADD COLUMN embedding vector(1536);

CREATE INDEX memories_embedding_hnsw_idx
    ON memories USING hnsw (embedding vector_cosine_ops);
