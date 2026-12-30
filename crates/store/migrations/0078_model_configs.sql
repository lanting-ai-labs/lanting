-- Team and personal model provider configurations.
--
-- A configuration stores a base URL, an encrypted bearer token and the model
-- metadata advertised to clients. Team configurations belong to a space and
-- are visible to its members; personal configurations belong to one user in
-- the current space and are visible only to that user.
CREATE TABLE model_configs (
    id                 uuid        PRIMARY KEY,
    tenant_id          uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id           uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    user_id            uuid        REFERENCES users (id) ON DELETE CASCADE,
    scope              text        NOT NULL CHECK (scope IN ('team', 'personal')),
    name               text        NOT NULL,
    provider           text        NOT NULL DEFAULT 'openai-compat',
    base_url           text        NOT NULL,
    api_key_ciphertext bytea       NOT NULL,
    api_key_nonce      bytea       NOT NULL,
    models             jsonb       NOT NULL DEFAULT '[]'::jsonb,
    created_at         timestamptz NOT NULL DEFAULT now(),
    updated_at         timestamptz NOT NULL DEFAULT now(),
    revoked_at         timestamptz,
    CONSTRAINT model_configs_scope_owner CHECK (
        (scope = 'team' AND user_id IS NULL)
        OR (scope = 'personal' AND user_id IS NOT NULL)
    )
);

CREATE INDEX model_configs_tenant_space_scope_idx
    ON model_configs (tenant_id, space_id, scope, created_at DESC);

CREATE INDEX model_configs_tenant_user_idx
    ON model_configs (tenant_id, user_id, created_at DESC)
    WHERE user_id IS NOT NULL;

ALTER TABLE model_configs ENABLE ROW LEVEL SECURITY;
ALTER TABLE model_configs FORCE ROW LEVEL SECURITY;
CREATE POLICY model_configs_tenant_isolation ON model_configs
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
