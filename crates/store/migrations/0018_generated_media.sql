-- Generated media (video/audio/image blobs) served through unguessable,
-- token-scoped URLs so chat messages only carry a short reference.
--
-- Like session_shares, the table is global because a public media URL is
-- resolved by its token before any tenant is known. Only the SHA-256 digest of
-- the token is stored; writes always happen inside a tenant transaction.

CREATE TABLE generated_media (
    id          uuid        PRIMARY KEY,
    tenant_id   uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id    uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    session_id  uuid        REFERENCES sessions (id) ON DELETE CASCADE,
    run_id      uuid        REFERENCES runs (id) ON DELETE SET NULL,
    kind        text        NOT NULL CHECK (kind IN ('image', 'video', 'audio')),
    mime        text        NOT NULL,
    byte_size   integer     NOT NULL CHECK (byte_size >= 0),
    bytes       bytea       NOT NULL,
    token_hash  text        NOT NULL UNIQUE,
    created_at  timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX generated_media_tenant_session_idx
    ON generated_media (tenant_id, space_id, session_id, created_at DESC);
