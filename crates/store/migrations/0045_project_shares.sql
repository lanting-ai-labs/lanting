-- Revocable public links for sharing Projects as templates.
--
-- Like session_shares and agent_shares this table is global because a public
-- token is resolved before any tenant is known. Only the SHA-256 digest of the
-- bearer token is stored; management queries still include tenant_id.

CREATE TABLE project_shares (
    id                 uuid        PRIMARY KEY,
    tenant_id          uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id           uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    project_id         uuid        NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    created_by_user_id uuid        REFERENCES users (id) ON DELETE SET NULL,
    token_hash         text        NOT NULL UNIQUE,
    expires_at         timestamptz,
    revoked_at         timestamptz,
    created_at         timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX project_shares_tenant_project_idx
    ON project_shares (tenant_id, project_id, created_at DESC);
