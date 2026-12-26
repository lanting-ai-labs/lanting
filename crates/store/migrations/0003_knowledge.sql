-- lanting M2 schema: the knowledge base (collections, documents, chunks).
--
-- Conventions follow 0001 and 0002:
--   * every tenant scoped table carries `tenant_id uuid NOT NULL`
--   * business tables additionally carry `space_id uuid`
--   * every index leads with `tenant_id`, except the two access method indexes
--     that cannot (pgvector HNSW and the tsvector GIN index, see below)
--   * row level security is enabled AND forced on every tenant scoped table
--
-- Retrieval runs on the same database as the rest of the platform: the dense
-- side uses pgvector (`embedding vector(1536)` + HNSW over `vector_cosine_ops`)
-- and the lexical side uses Postgres full text search (`tsv tsvector` + GIN).
-- The two rankings are fused with Reciprocal Rank Fusion inside one SQL
-- statement, see `crates/knowledge/src/search.rs` and ADR 0009.
--
-- `vector(1536)` is the dimension of the embedding model the schema is built
-- for. The dimension is baked into the column type, so changing it is a
-- migration, not a configuration knob: `LANTING_EMBEDDING_DIM` only exists so
-- a deployment that configures a different model gets a loud warning at
-- startup instead of a failed insert at ingest time.

CREATE EXTENSION IF NOT EXISTS vector;

-- ---------------------------------------------------------------------------
-- Tenant scoped tables
-- ---------------------------------------------------------------------------

-- A named grouping of documents inside one space. Names are unique per space.
CREATE TABLE collections (
    id         uuid        PRIMARY KEY,
    tenant_id  uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id   uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    name       text        NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);

-- One row per uploaded document. `content` keeps the extracted plain text the
-- worker chunks and embeds; `byte_size` is its size in bytes, so the API can
-- report it without shipping the payload back. `status` is the ingestion state
-- machine: pending -> indexing -> ready | failed, and `error` carries the
-- reason a document ended up failed.
--
-- `collection_id` is nullable: a document may be uploaded before it is filed
-- into a collection, and deleting a collection detaches its documents instead
-- of deleting them.
CREATE TABLE documents (
    id            uuid        PRIMARY KEY,
    tenant_id     uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id      uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    collection_id uuid        REFERENCES collections (id) ON DELETE SET NULL,
    name          text        NOT NULL,
    mime          text        NOT NULL,
    byte_size     bigint      NOT NULL DEFAULT 0 CHECK (byte_size >= 0),
    content       text        NOT NULL DEFAULT '',
    status        text        NOT NULL DEFAULT 'pending' CHECK (status IN (
                                  'pending',
                                  'indexing',
                                  'ready',
                                  'failed'
                              )),
    error         text,
    created_at    timestamptz NOT NULL DEFAULT now(),
    updated_at    timestamptz NOT NULL DEFAULT now()
);

-- One row per chunk of a document. `embedding` is nullable on purpose: when
-- the embedding service is unavailable the chunk can still be stored and
-- searched through `tsv`, and the document ends up `failed` with the reason in
-- `documents.error`.
--
-- `tsv` is a generated column, so the lexical index can never drift from
-- `content`; `char_offset` is the offset of the chunk in the source text in
-- characters (not bytes, so CJK text keeps sensible offsets) and `page` is the
-- page number when the extractor reported one.
CREATE TABLE chunks (
    id          uuid        PRIMARY KEY,
    tenant_id   uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id    uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    document_id uuid        NOT NULL REFERENCES documents (id) ON DELETE CASCADE,
    chunk_index integer     NOT NULL CHECK (chunk_index >= 0),
    content     text        NOT NULL,
    page        integer,
    char_offset integer     NOT NULL DEFAULT 0 CHECK (char_offset >= 0),
    embedding   vector(1536),
    tsv         tsvector    GENERATED ALWAYS AS (to_tsvector('english', content)) STORED,
    created_at  timestamptz NOT NULL DEFAULT now()
);

-- ---------------------------------------------------------------------------
-- Indexes
-- ---------------------------------------------------------------------------

-- Hot path: listing the collections of a space, and the uniqueness rule
-- "one name per space".
CREATE UNIQUE INDEX collections_tenant_space_name_key
    ON collections (tenant_id, space_id, name);
CREATE INDEX collections_tenant_space_created_idx
    ON collections (tenant_id, space_id, created_at DESC);

-- Hot path: the worker polls `status = 'pending'`, the gateway lists the
-- documents of a space or of one collection.
CREATE INDEX documents_tenant_space_status_idx
    ON documents (tenant_id, space_id, status);
CREATE INDEX documents_tenant_collection_idx
    ON documents (tenant_id, collection_id);

-- Idempotency key of ingestion: re-indexing a document replaces its chunks,
-- and the unique key makes a double insert a conflict instead of a duplicate.
CREATE UNIQUE INDEX chunks_tenant_document_chunk_key
    ON chunks (tenant_id, document_id, chunk_index);

-- Dense retrieval: HNSW over cosine distance. The index is single column by
-- construction — neither pgvector nor a GIN index can lead with `tenant_id` —
-- so the tenant and space predicates are applied as filters on top of the
-- index scan; isolation still comes from row level security, see ADR 0009.
CREATE INDEX chunks_embedding_hnsw_idx
    ON chunks USING hnsw (embedding vector_cosine_ops);

-- Lexical retrieval: the GIN index that serves `tsv @@ websearch_to_tsquery`.
CREATE INDEX chunks_tsv_gin_idx
    ON chunks USING gin (tsv);

-- ---------------------------------------------------------------------------
-- Row level security
--
-- Same predicate as 0001 and 0002: `app.tenant_id` is installed by
-- `Store::begin_tenant` with `set_config('app.tenant_id', $1, true)` and is
-- transaction local. A missing setting raises on the cast, so a query outside
-- a tenant transaction fails loudly instead of leaking rows.
-- ---------------------------------------------------------------------------

ALTER TABLE collections ENABLE ROW LEVEL SECURITY;
ALTER TABLE collections FORCE ROW LEVEL SECURITY;
CREATE POLICY collections_tenant_isolation ON collections
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);

ALTER TABLE documents ENABLE ROW LEVEL SECURITY;
ALTER TABLE documents FORCE ROW LEVEL SECURITY;
CREATE POLICY documents_tenant_isolation ON documents
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);

ALTER TABLE chunks ENABLE ROW LEVEL SECURITY;
ALTER TABLE chunks FORCE ROW LEVEL SECURITY;
CREATE POLICY chunks_tenant_isolation ON chunks
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
