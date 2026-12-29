-- Per-user GitHub connections for repository-aware coding workflows.
--
-- Access tokens are sealed with the deployment master key. Only the owner can
-- read or replace their connection, and every query remains tenant scoped by
-- row level security.

CREATE TABLE github_connections (
    tenant_id        uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id         uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    user_id          uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    login            text        NOT NULL CHECK (char_length(btrim(login)) BETWEEN 1 AND 200),
    display_name     text        NOT NULL DEFAULT '' CHECK (char_length(display_name) <= 300),
    avatar_url       text        NOT NULL DEFAULT '' CHECK (char_length(avatar_url) <= 2000),
    token_ciphertext bytea       NOT NULL CHECK (octet_length(token_ciphertext) > 0),
    token_nonce      bytea       NOT NULL CHECK (octet_length(token_nonce) = 12),
    created_at       timestamptz NOT NULL DEFAULT now(),
    updated_at       timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, space_id, user_id)
);

ALTER TABLE github_connections ENABLE ROW LEVEL SECURITY;
ALTER TABLE github_connections FORCE ROW LEVEL SECURITY;
CREATE POLICY github_connections_tenant_isolation ON github_connections
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
