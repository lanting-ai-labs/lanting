-- Space hierarchy, inherited team configuration, workspace plugins and
-- self-hosted administrator password authentication.

ALTER TABLE spaces
    ADD COLUMN description text NOT NULL DEFAULT '',
    ADD COLUMN parent_space_id uuid REFERENCES spaces (id) ON DELETE SET NULL,
    ADD COLUMN inherit_from_parent boolean NOT NULL DEFAULT true,
    ADD CONSTRAINT spaces_parent_not_self
        CHECK (parent_space_id IS NULL OR parent_space_id <> id),
    ADD CONSTRAINT spaces_description_length
        CHECK (char_length(description) <= 2000);

CREATE INDEX spaces_tenant_parent_idx
    ON spaces (tenant_id, parent_space_id);

-- Local (self-hosted) password credentials. The table is global so login can
-- find a user by email before a tenant context is established.
CREATE TABLE local_credentials (
    user_id              uuid        PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    tenant_id            uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    password_hash        text        NOT NULL,
    must_change_password boolean     NOT NULL DEFAULT true,
    setup_completed      boolean     NOT NULL DEFAULT false,
    updated_at           timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX local_credentials_tenant_user_idx
    ON local_credentials (tenant_id, user_id);

-- Opaque browser/desktop sessions issued by password login. Global for the
-- same reason as pat_tokens and service_account_tokens: the token hash must be
-- resolved before the tenant is known.
CREATE TABLE auth_sessions (
    id         uuid        PRIMARY KEY,
    tenant_id  uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    user_id    uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    token_hash text        NOT NULL UNIQUE,
    expires_at timestamptz NOT NULL,
    revoked_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    CHECK (expires_at > created_at)
);

CREATE INDEX auth_sessions_tenant_user_idx
    ON auth_sessions (tenant_id, user_id, created_at DESC);

-- Server-delivered workspace plugin descriptors (signed NSH extensions or
-- extension feed entries). Child spaces inherit parent entries by default.
CREATE TABLE workspace_plugins (
    id           uuid        PRIMARY KEY,
    tenant_id    uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id     uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    plugin_id    text        NOT NULL CHECK (char_length(btrim(plugin_id)) BETWEEN 1 AND 160),
    name         text        NOT NULL CHECK (char_length(btrim(name)) BETWEEN 1 AND 160),
    version      text        NOT NULL DEFAULT '',
    description  text        NOT NULL DEFAULT '',
    manifest_url text,
    enabled      boolean     NOT NULL DEFAULT true,
    created_at   timestamptz NOT NULL DEFAULT now(),
    updated_at   timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, space_id, plugin_id)
);

CREATE INDEX workspace_plugins_tenant_space_idx
    ON workspace_plugins (tenant_id, space_id, updated_at DESC);

ALTER TABLE workspace_plugins ENABLE ROW LEVEL SECURITY;
ALTER TABLE workspace_plugins FORCE ROW LEVEL SECURITY;
CREATE POLICY workspace_plugins_tenant_isolation ON workspace_plugins
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
