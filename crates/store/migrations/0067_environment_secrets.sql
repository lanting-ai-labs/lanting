-- Per-user encrypted secrets for reusable cloud-computer environments.
--
-- Environment profiles only declare secret names. Values live in this
-- personal vault, sealed with LANTING_MASTER_KEY, and are resolved only for
-- the user creating a computer.

CREATE TABLE environment_secrets (
    id         uuid        PRIMARY KEY,
    tenant_id  uuid        NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    space_id   uuid        NOT NULL REFERENCES spaces (id) ON DELETE CASCADE,
    user_id    uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name       text        NOT NULL CHECK (
        char_length(name) BETWEEN 1 AND 128
        AND name = upper(name)
        AND name ~ '^[A-Z_][A-Z0-9_]*$'
    ),
    ciphertext bytea       NOT NULL CHECK (octet_length(ciphertext) >= 16),
    nonce      bytea       NOT NULL CHECK (octet_length(nonce) = 12),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, space_id, user_id, name)
);

ALTER TABLE environment_secrets ENABLE ROW LEVEL SECURITY;
ALTER TABLE environment_secrets FORCE ROW LEVEL SECURITY;
CREATE POLICY environment_secrets_tenant_isolation ON environment_secrets
    USING (tenant_id = current_setting('app.tenant_id')::uuid)
    WITH CHECK (tenant_id = current_setting('app.tenant_id')::uuid);
