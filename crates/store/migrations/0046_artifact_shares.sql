-- Revocable public links for Canvas artifacts.
--
-- The table is global like the other share tables because a bearer token is
-- resolved before any tenant is known. Only the SHA-256 digest of the token is
-- stored; every management query still includes tenant_id.

CREATE TABLE artifact_shares (
    id                 uuid        PRIMARY KEY,
    tenant_id          uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id           uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    artifact_id        uuid        NOT NULL REFERENCES artifacts (id) ON DELETE CASCADE,
    created_by_user_id uuid        REFERENCES users (id) ON DELETE SET NULL,
    token_hash         text        NOT NULL UNIQUE,
    expires_at         timestamptz,
    revoked_at         timestamptz,
    created_at         timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX artifact_shares_tenant_artifact_idx
    ON artifact_shares (tenant_id, artifact_id, created_at DESC);
