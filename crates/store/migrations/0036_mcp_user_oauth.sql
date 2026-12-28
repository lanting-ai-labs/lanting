-- Per-user OAuth credentials for MCP servers.
--
-- Client registration and authorization-server metadata remain on
-- `mcp_servers.oauth`. Access and refresh tokens live in `mcp_user_oauth` and
-- are keyed by the user who completed the authorization flow, so one space
-- member can never invoke a connector with another member's grant.

CREATE TABLE mcp_user_oauth (
    tenant_id     uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id      uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    mcp_server_id uuid        NOT NULL REFERENCES mcp_servers (id) ON DELETE CASCADE,
    user_id       uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    oauth         jsonb       NOT NULL DEFAULT '{}'::jsonb,
    updated_at    timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, mcp_server_id, user_id)
);

ALTER TABLE mcp_user_oauth ENABLE ROW LEVEL SECURITY;
ALTER TABLE mcp_user_oauth FORCE ROW LEVEL SECURITY;
CREATE POLICY mcp_user_oauth_tenant_isolation ON mcp_user_oauth
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);

-- Previous releases stored one token for the whole space. Never assign that
-- grant to an arbitrary user: discard the token fields while keeping client
-- metadata so each member reconnects explicitly.
ALTER TABLE mcp_servers DISABLE ROW LEVEL SECURITY;
UPDATE mcp_servers
   SET oauth = oauth - ARRAY[
       'access_token_ciphertext',
       'access_token_nonce',
       'refresh_token_ciphertext',
       'refresh_token_nonce',
       'token_type',
       'scope',
       'expires_at',
       'connected_at'
   ]::text[]
 WHERE oauth ?| ARRAY[
       'access_token_ciphertext',
       'access_token_nonce',
       'refresh_token_ciphertext',
       'refresh_token_nonce',
       'token_type',
       'scope',
       'expires_at',
       'connected_at'
   ]::text[];
ALTER TABLE mcp_servers ENABLE ROW LEVEL SECURITY;
ALTER TABLE mcp_servers FORCE ROW LEVEL SECURITY;
