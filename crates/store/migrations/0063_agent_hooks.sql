-- Managed MCP lifecycle hooks for agent runs.
--
-- Hooks are created by workspace owners/admins and are therefore trusted by
-- policy. The worker evaluates matching hooks against an existing MCP server
-- connection; hook definitions never contain secrets.

CREATE TABLE agent_hooks (
    id              uuid        PRIMARY KEY,
    tenant_id       uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id        uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    name            text        NOT NULL CHECK (char_length(btrim(name)) BETWEEN 1 AND 120),
    event           text        NOT NULL CHECK (
                        event IN ('SessionStart', 'UserPromptSubmit', 'PreToolUse', 'PostToolUse', 'Stop')
                    ),
    matcher         text        NOT NULL DEFAULT '' CHECK (char_length(matcher) <= 500),
    server_name     text        NOT NULL CHECK (char_length(btrim(server_name)) BETWEEN 1 AND 120),
    tool_name       text        NOT NULL CHECK (char_length(btrim(tool_name)) BETWEEN 1 AND 120),
    input_template  jsonb       NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(input_template) = 'object'),
    timeout_secs    integer     NOT NULL DEFAULT 600 CHECK (timeout_secs BETWEEN 1 AND 600),
    enabled         boolean     NOT NULL DEFAULT true,
    created_by_user_id uuid     NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, space_id, name)
);

CREATE INDEX agent_hooks_tenant_space_event_idx
    ON agent_hooks (tenant_id, space_id, event, enabled, created_at);

ALTER TABLE agent_hooks ENABLE ROW LEVEL SECURITY;
ALTER TABLE agent_hooks FORCE ROW LEVEL SECURITY;
CREATE POLICY agent_hooks_tenant_isolation ON agent_hooks
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
