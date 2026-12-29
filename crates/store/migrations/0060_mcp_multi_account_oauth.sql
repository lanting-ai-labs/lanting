-- Multiple OAuth accounts per user and MCP server.
--
-- Existing single-account grants are copied as the default account. The
-- legacy `mcp_user_oauth` table remains for rollback compatibility but new
-- authorization flows and worker execution use `mcp_user_oauth_accounts`.

CREATE TABLE mcp_user_oauth_accounts (
    id            uuid        PRIMARY KEY,
    tenant_id     uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id      uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    mcp_server_id uuid        NOT NULL REFERENCES mcp_servers (id) ON DELETE CASCADE,
    user_id       uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    label         text        NOT NULL CHECK (char_length(btrim(label)) BETWEEN 1 AND 80),
    account_hint  text        NOT NULL DEFAULT '' CHECK (char_length(account_hint) <= 200),
    oauth         jsonb       NOT NULL DEFAULT '{}'::jsonb,
    is_default    boolean     NOT NULL DEFAULT false,
    created_at    timestamptz NOT NULL DEFAULT now(),
    updated_at    timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, mcp_server_id, user_id, label)
);

CREATE UNIQUE INDEX mcp_user_oauth_accounts_default_idx
    ON mcp_user_oauth_accounts (tenant_id, mcp_server_id, user_id)
    WHERE is_default;

CREATE INDEX mcp_user_oauth_accounts_tenant_user_idx
    ON mcp_user_oauth_accounts (tenant_id, space_id, user_id, mcp_server_id, created_at);

ALTER TABLE mcp_user_oauth_accounts ENABLE ROW LEVEL SECURITY;
ALTER TABLE mcp_user_oauth_accounts FORCE ROW LEVEL SECURITY;
CREATE POLICY mcp_user_oauth_accounts_tenant_isolation ON mcp_user_oauth_accounts
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);

INSERT INTO mcp_user_oauth_accounts
    (id, tenant_id, space_id, mcp_server_id, user_id, label, oauth, is_default, created_at, updated_at)
SELECT gen_random_uuid(), tenant_id, space_id, mcp_server_id, user_id,
       '默认账号', oauth, true, updated_at, updated_at
  FROM mcp_user_oauth;

ALTER TABLE mcp_oauth_states
    ADD COLUMN connection_id uuid,
    ADD COLUMN connection_label text,
    ADD COLUMN account_hint text;
