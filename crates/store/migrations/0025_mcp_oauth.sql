-- OAuth metadata and sealed tokens for space-level MCP connections.
--
-- `mcp_oauth_states` is deliberately global: the authorization callback is
-- reached by the user's browser without a bearer token, so the unguessable
-- SHA-256 state hash is the only lookup key. Rows expire after ten minutes and
-- are deleted atomically when consumed.

ALTER TABLE mcp_servers
    ADD COLUMN oauth jsonb NOT NULL DEFAULT '{}'::jsonb;

CREATE TABLE mcp_oauth_states (
    state_hash    text        PRIMARY KEY,
    tenant_id     uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id      uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    mcp_server_id uuid        NOT NULL REFERENCES mcp_servers (id) ON DELETE CASCADE,
    user_id       uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    code_verifier text        NOT NULL,
    redirect_uri  text        NOT NULL,
    expires_at    timestamptz NOT NULL,
    created_at    timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX mcp_oauth_states_expiry_idx
    ON mcp_oauth_states (expires_at);
CREATE INDEX mcp_oauth_states_server_idx
    ON mcp_oauth_states (tenant_id, mcp_server_id);
