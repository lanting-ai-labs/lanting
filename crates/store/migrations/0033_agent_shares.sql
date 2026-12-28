-- Revocable public links for sharing and installing Agent definitions.
--
-- The table is global like session_shares because a public token is resolved
-- before any tenant is known. Only the SHA-256 digest of the bearer token is
-- stored; all management queries still include tenant_id.

CREATE TABLE agent_shares (
    id                 uuid        PRIMARY KEY,
    tenant_id          uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id           uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    agent_id           uuid        NOT NULL REFERENCES agents (id) ON DELETE CASCADE,
    created_by_user_id uuid        REFERENCES users (id) ON DELETE SET NULL,
    token_hash         text        NOT NULL UNIQUE,
    expires_at         timestamptz,
    revoked_at         timestamptz,
    created_at         timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX agent_shares_tenant_agent_idx
    ON agent_shares (tenant_id, agent_id, created_at DESC);
