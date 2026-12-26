-- lanting M4-M6: persisted MCP servers, skills, space policy, rolling
-- summaries and the agent definition attached to a run.
--
-- Conventions follow 0001-0010: every tenant-scoped table carries
-- `tenant_id`, every index leads with it, and RLS is both enabled and forced.

ALTER TABLE runs
    ADD COLUMN agent_id uuid REFERENCES agents (id) ON DELETE SET NULL;

CREATE INDEX runs_tenant_agent_idx ON runs (tenant_id, agent_id);

CREATE TABLE mcp_servers (
    id                uuid        PRIMARY KEY,
    tenant_id         uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id          uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    name              text        NOT NULL,
    transport         text        NOT NULL CHECK (transport IN ('http', 'stdio')),
    endpoint          text,
    command           text,
    args              jsonb       NOT NULL DEFAULT '[]'::jsonb,
    bearer_ciphertext bytea,
    bearer_nonce      bytea,
    allowed_tools     text[]      NOT NULL DEFAULT '{}',
    approval_policy   text        NOT NULL DEFAULT 'ask' CHECK (approval_policy IN ('auto', 'ask', 'deny')),
    enabled           boolean     NOT NULL DEFAULT true,
    created_at        timestamptz NOT NULL DEFAULT now(),
    updated_at        timestamptz NOT NULL DEFAULT now(),
    CHECK (
        (transport = 'http' AND endpoint IS NOT NULL AND command IS NULL)
        OR (transport = 'stdio' AND command IS NOT NULL AND endpoint IS NULL)
    ),
    CHECK (
        (bearer_ciphertext IS NULL AND bearer_nonce IS NULL)
        OR (bearer_ciphertext IS NOT NULL AND bearer_nonce IS NOT NULL)
    )
);

CREATE UNIQUE INDEX mcp_servers_tenant_space_name_key
    ON mcp_servers (tenant_id, space_id, name);
CREATE INDEX mcp_servers_tenant_space_enabled_idx
    ON mcp_servers (tenant_id, space_id, enabled);

CREATE TABLE skills (
    id          uuid        PRIMARY KEY,
    tenant_id   uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id    uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    name        text        NOT NULL,
    description text        NOT NULL,
    version     text        NOT NULL DEFAULT '',
    body        text        NOT NULL,
    scripts     text[]      NOT NULL DEFAULT '{}',
    assets      text[]      NOT NULL DEFAULT '{}',
    ui_package  text,
    source_url  text,
    enabled     boolean     NOT NULL DEFAULT true,
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now()
);

CREATE UNIQUE INDEX skills_tenant_space_name_key
    ON skills (tenant_id, space_id, name);
CREATE INDEX skills_tenant_space_enabled_idx
    ON skills (tenant_id, space_id, enabled);

CREATE TABLE space_settings (
    tenant_id      uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id       uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    allowed_models text[]      NOT NULL DEFAULT '{}',
    updated_at     timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, space_id)
);

CREATE TABLE session_summaries (
    tenant_id        uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id         uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    session_id       uuid        NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    summary          text        NOT NULL,
    covered_messages integer     NOT NULL DEFAULT 0 CHECK (covered_messages >= 0),
    updated_at       timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, session_id)
);

CREATE INDEX session_summaries_tenant_space_idx
    ON session_summaries (tenant_id, space_id, updated_at DESC);

ALTER TABLE mcp_servers ENABLE ROW LEVEL SECURITY;
ALTER TABLE mcp_servers FORCE ROW LEVEL SECURITY;
CREATE POLICY mcp_servers_tenant_isolation ON mcp_servers
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);

ALTER TABLE skills ENABLE ROW LEVEL SECURITY;
ALTER TABLE skills FORCE ROW LEVEL SECURITY;
CREATE POLICY skills_tenant_isolation ON skills
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);

ALTER TABLE space_settings ENABLE ROW LEVEL SECURITY;
ALTER TABLE space_settings FORCE ROW LEVEL SECURITY;
CREATE POLICY space_settings_tenant_isolation ON space_settings
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);

ALTER TABLE session_summaries ENABLE ROW LEVEL SECURITY;
ALTER TABLE session_summaries FORCE ROW LEVEL SECURITY;
CREATE POLICY session_summaries_tenant_isolation ON session_summaries
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
