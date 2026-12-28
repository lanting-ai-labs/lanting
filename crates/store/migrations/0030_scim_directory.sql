-- SCIM 2.0 directory state for enterprise identity-provider provisioning.

CREATE TABLE scim_users (
    tenant_id    uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id     uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    user_id      uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    external_id  text,
    user_name    text        NOT NULL,
    display_name text        NOT NULL,
    role         text        NOT NULL CHECK (role IN ('owner', 'admin', 'member', 'viewer')),
    active       boolean     NOT NULL DEFAULT true,
    created_at   timestamptz NOT NULL DEFAULT now(),
    updated_at   timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, space_id, user_id),
    UNIQUE (tenant_id, space_id, external_id),
    CHECK (external_id IS NULL OR btrim(external_id) <> ''),
    CHECK (user_name = lower(btrim(user_name)) AND user_name <> '')
);

CREATE INDEX scim_users_tenant_space_updated_idx
    ON scim_users (tenant_id, space_id, updated_at DESC, user_id);

ALTER TABLE scim_users ENABLE ROW LEVEL SECURITY;
ALTER TABLE scim_users FORCE ROW LEVEL SECURITY;
CREATE POLICY scim_users_tenant_isolation ON scim_users
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
