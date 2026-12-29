-- Non-human workspace identities and their scoped, expiring access tokens.
--
-- Service accounts use a shadow users row so existing runs, sessions, usage,
-- audit records and foreign keys are attributed to a stable workspace actor.
-- Human member lists exclude these rows. The service_accounts table is
-- tenant-scoped and protected by RLS; service_account_tokens is global so a
-- token hash can be resolved before the tenant is known, like pat_tokens.

ALTER TABLE users
    ADD COLUMN is_service_account boolean NOT NULL DEFAULT false;

CREATE TABLE service_accounts (
    id                 uuid        PRIMARY KEY,
    tenant_id          uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id           uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    user_id            uuid        NOT NULL UNIQUE REFERENCES users (id) ON DELETE CASCADE,
    name               text        NOT NULL CHECK (char_length(btrim(name)) BETWEEN 1 AND 120),
    role               text        NOT NULL CHECK (role IN ('owner', 'admin', 'member', 'viewer')),
    enabled            boolean     NOT NULL DEFAULT true,
    created_by_user_id uuid        REFERENCES users (id) ON DELETE SET NULL,
    created_at         timestamptz NOT NULL DEFAULT now(),
    updated_at         timestamptz NOT NULL DEFAULT now()
);

CREATE UNIQUE INDEX service_accounts_tenant_space_name_idx
    ON service_accounts (tenant_id, space_id, lower(name));
CREATE INDEX service_accounts_tenant_space_created_idx
    ON service_accounts (tenant_id, space_id, created_at DESC);

ALTER TABLE service_accounts ENABLE ROW LEVEL SECURITY;
ALTER TABLE service_accounts FORCE ROW LEVEL SECURITY;
CREATE POLICY service_accounts_tenant_isolation ON service_accounts
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);

CREATE TABLE service_account_tokens (
    id                 uuid        PRIMARY KEY,
    tenant_id          uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id           uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    service_account_id uuid        NOT NULL REFERENCES service_accounts (id) ON DELETE CASCADE,
    name               text        NOT NULL CHECK (char_length(btrim(name)) BETWEEN 1 AND 120),
    token_hash         text        NOT NULL UNIQUE,
    scopes             text[]      NOT NULL DEFAULT '{}' CHECK (cardinality(scopes) <= 16),
    expires_at         timestamptz NOT NULL,
    created_by_user_id uuid        REFERENCES users (id) ON DELETE SET NULL,
    created_at         timestamptz NOT NULL DEFAULT now(),
    revoked_at         timestamptz,
    CHECK (expires_at > created_at)
);

CREATE INDEX service_account_tokens_tenant_space_account_idx
    ON service_account_tokens (tenant_id, space_id, service_account_id, created_at DESC);
