-- Per-user OAuth 2.1 credentials for Agent HTTP Actions.
--
-- Client configuration (authorization/token URLs, client id, sealed client
-- secret and scopes) remains with each Action in `agents.actions`. Access and
-- refresh tokens live in `agent_action_oauth_tokens`, keyed by the acting user,
-- so one space member can never invoke an Action with another member's grant.

CREATE TABLE agent_action_oauth_tokens (
    tenant_id   uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id    uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    agent_id    uuid        NOT NULL REFERENCES agents (id) ON DELETE CASCADE,
    action_name text        NOT NULL CHECK (length(action_name) BETWEEN 1 AND 64),
    user_id     uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    oauth       jsonb       NOT NULL DEFAULT '{}'::jsonb,
    updated_at  timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, agent_id, action_name, user_id)
);

ALTER TABLE agent_action_oauth_tokens ENABLE ROW LEVEL SECURITY;
ALTER TABLE agent_action_oauth_tokens FORCE ROW LEVEL SECURITY;
CREATE POLICY agent_action_oauth_tokens_tenant_isolation ON agent_action_oauth_tokens
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);

-- The browser callback is unauthenticated. Like `mcp_oauth_states`, the
-- unguessable SHA-256 state hash is the lookup key and rows are deleted
-- atomically after one use.
CREATE TABLE agent_action_oauth_states (
    state_hash  text        PRIMARY KEY,
    tenant_id   uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id    uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    agent_id    uuid        NOT NULL REFERENCES agents (id) ON DELETE CASCADE,
    action_name text        NOT NULL CHECK (length(action_name) BETWEEN 1 AND 64),
    user_id     uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    code_verifier text      NOT NULL,
    redirect_uri  text      NOT NULL,
    expires_at    timestamptz NOT NULL,
    created_at    timestamptz NOT NULL DEFAULT now()
);
