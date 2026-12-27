-- Library tokens for generated media.
--
-- `generated_media.token_hash` keeps the original message URL valid. Each
-- library listing mints a fresh token per item in this table so the original
-- token is never exposed again; the public `/media/{token}` lookup resolves
-- both tables.

CREATE TABLE generated_media_tokens (
    token_hash  text        PRIMARY KEY,
    media_id    uuid        NOT NULL REFERENCES generated_media (id) ON DELETE CASCADE,
    tenant_id   uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id    uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    created_at  timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX generated_media_tokens_media_idx
    ON generated_media_tokens (media_id);
CREATE INDEX generated_media_tokens_tenant_idx
    ON generated_media_tokens (tenant_id, space_id, created_at DESC);
